import { AnonymousIdentity, HttpAgent } from '@icp-sdk/core/agent';
import { Principal } from '@icp-sdk/core/principal';
import { createCodec } from 'wire-runtime';
import { requestForm, hex } from './form';
import { canisterDeclarations, methodDeclarations } from './types';

const element = (name: string) => document.getElementById(name)!;
const actors = element('actors') as HTMLSelectElement;
const search = element('search') as HTMLInputElement;
const notice = element('notice');
const node = (tag: string, text = '') => Object.assign(document.createElement(tag), {textContent:text});
const data = await (await fetch('/console.json')).json();
const application = element('application') as HTMLAnchorElement;
if (Number.isInteger(data.app_port) && data.app_port > 0 && data.app_port <= 65535) {
  application.href = 'http://localhost:' + data.app_port + '/';
  application.hidden = false;
}
let connection = data.connection;
const methods = data.methods;
let inventory = data.contracts ?? {};
const imported = new Map<string, Map<string, any>>();

function names() {
  const prior = actors.value;
  actors.replaceChildren(...Array.from(new Set([...Object.keys(methods), ...Object.keys(connection?.canisters ?? {}), ...Object.keys(inventory)])).sort().map(n => new Option(n,n)));
  if ([...actors.options].some(o => o.value === prior)) actors.value = prior;
  render();
}

function schemaFor(actor: string, name: string) {
  const loose = imported.get(actor)?.get(name);
  if (loose) return loose;
  const m = inventory[actor]?.[name];
  if (!m) return;
  const {Root: Request,...inputs} = m.request.schema;
  const {Root: Response,...outputs} = m.reply.schema;
  return {id:m.id, schemas:{...inputs,...outputs,Request,Response}, request:m.request_limits,response:m.reply_limits};
}

function metadata(m: any) {
  return {id:m.id,request:{k:'ref',name:'Request'},response:{k:'ref',name:'Response'},
    requestBytes:m.request.bytes,responseBytes:m.response.bytes,
    requestNodes:m.request.nodes,responseNodes:m.response.nodes,
    requestDepth:m.request.depth,responseDepth:m.response.depth};
}

function agentConfig(c: any) {
  const gateway = new URL(c.gateway);
  if (gateway.protocol !== 'http:' || !['localhost','127.0.0.1','[::1]'].includes(gateway.hostname)
      || gateway.username || gateway.password || gateway.pathname !== '/' || gateway.search || gateway.hash)
    throw Error('Select a local simulator gateway.');
  const key = c.root_key;
  const bytes = typeof key === 'string' && /^(?:[a-f\d]{2})+$/i.test(key) ? Uint8Array.from(key.match(/../g)!, b => parseInt(b,16))
    : Array.isArray(key) && key.every(b => Number.isInteger(b) && b >= 0 && b <= 255) ? Uint8Array.from(key) : null;
  if (!bytes?.length) throw Error('Connection needs a pinned root key.');
  return {host:gateway.origin,rootKey:bytes,shouldFetchRootKey:false,retryTimes:0};
}

const modeFilter = element('mode') as HTMLSelectElement;
const historyList = element('history-list');
const clearHistory = element('clear-history') as HTMLButtonElement;

function updateHistoryCount() {
  element('history-count').textContent = String(historyList.childElementCount);
  clearHistory.disabled = historyList.childElementCount === 0;
}
function resetHistory() {
  historyList.replaceChildren();
  updateHistoryCount();
}
clearHistory.onclick = resetHistory;

function jsonText(value: unknown): string {
  return JSON.stringify(value, (_, v) => typeof v === 'bigint' ? v + 'n' :
    v instanceof Uint8Array ? {$hex:hex(v)} : v, 2);
}

function beginCall(actor: string, name: string, mode: string, target: string) {
  const entry = document.createElement('details');
  const time = new Date().toLocaleTimeString();
  const label = time + ' · ' + actor + '.' + name + ' · ' + mode;
  const title = node('summary', label + ' · Pending');
  entry.append(title, node('code', target));
  const item = node('li');
  item.append(entry);
  historyList.prepend(item);
  if (historyList.childElementCount > 50) historyList.lastElementChild!.remove();
  updateHistoryCount();
  function detail(caption: string, text: string) {
    const preview = text.length > 4096 ? text.slice(0, 4096) + '…' : text;
    entry.append(node('strong', caption), node('pre', preview));
  }
  return {
    request(value: unknown) { detail('Request', jsonText(value)); },
    finish(status: 'Reply' | 'Error', text: string) {
      title.textContent = label + ' · ' + status;
      detail(status, text);
    }
  };
}

function copyTypes(text: () => string) {
  const button = node('button', 'Copy TypeScript');
  button.onclick = async () => {
    try {
      await navigator.clipboard.writeText(text());
      notice.textContent = 'TypeScript copied.';
    } catch {
      notice.textContent = 'Clipboard access failed. Select the declaration or use Download TypeScript.';
    }
  };
  return button;
}

function filterMethods() {
  const term = search.value.trim().toLowerCase();
  const mode = modeFilter.value;
  const cards = element('methods').querySelectorAll<HTMLDetailsElement>('details[data-mode]');
  let visible = 0;
  for (const card of cards) {
    const matchesMode = !mode || card.dataset.mode === mode ||
      (mode === 'query' && card.dataset.mode === 'composite_query');
    card.hidden = !(matchesMode && card.dataset.name!.toLowerCase().includes(term));
    if (!card.hidden) visible++;
  }
  element('no-matches').hidden = cards.length === 0 || visible > 0;
}

function render() {
  const actor = actors.value;
  const target = connection?.canisters?.[actor];
  element('fleet').textContent = [connection?.app,connection?.fleet,connection?.gateway].filter(Boolean).join(' / ');
  element('target').textContent = target ?? 'No installed principal for this canister.';
  const panel = element('methods');
  panel.replaceChildren();
  const exports = new Map<string,string>((methods[actor] ?? []).map((e:any) => [e.name,e.mode]));
  for(const [name,e] of Object.entries<any>(inventory[actor] ?? {})) if(!exports.has(name)) exports.set(name,e.mode);
  for(const name of imported.get(actor)?.keys() ?? []) if(!exports.has(name)) exports.set(name,'unknown');
  const rows = [...exports].sort(([a],[b]) => a.localeCompare(b)).map(([name,mode]) => ({
    name, mode, access:'application-defined', schemas:schemaFor(actor,name)?.schemas
  }));
  if(rows.length) {
    const download = node('button','Download TypeScript');
    download.onclick = () => {
      const url = URL.createObjectURL(new Blob([canisterDeclarations(actor,rows)],{type:'text/plain'}));
      const a = Object.assign(document.createElement('a'),{href:url,download:actor+'.ts'}); a.click(); setTimeout(()=>URL.revokeObjectURL(url),1000);
    };
    const actions = node('div');
    actions.className = 'actions';
    actions.append(copyTypes(() => canisterDeclarations(actor, rows)), download);
    panel.append(actions);
  } else panel.append(node('p','Load Wire contracts to inspect endpoints.'));
  const empty = node('p', 'No matching endpoints.');
  empty.id = 'no-matches';
  panel.append(empty);
  for(const row of rows) {
    const card = node('details'), title = node('summary',row.name+' · '+row.mode);
    card.dataset.name = row.name;
    card.dataset.mode = row.mode;
    card.append(title); panel.append(card);
    card.addEventListener('toggle', () => {
      if (!(card as HTMLDetailsElement).open || card.children.length > 1) return;
      try {
        if(!row.schemas) {card.append(node('p','Load this endpoint’s Wire manifest to inspect its request.'));return;}
        const m = schemaFor(actor,row.name);
        const declaration = methodDeclarations(actor, row);
        card.append(node('pre', declaration), copyTypes(() => declaration));
        const form = requestForm(m.schemas.Request,m.schemas);
        card.append(form.el);
        if (!target || !connection?.gateway || !connection?.root_key || !['query','composite_query','update'].includes(row.mode)) return;
        const call = node('button',row.mode === 'update' ? 'Send anonymous update' : 'Run anonymous query') as HTMLButtonElement;
        const output = node('pre'); output.hidden=true;
        call.onclick = async () => {
          call.disabled=true; output.hidden=false;
          const record = beginCall(actor, row.name, row.mode, target);
          try {
            const codec = createCodec(metadata(m),m.schemas);
            const request = form.read();
            record.request(request);
            const arg = codec.encodeRequest(request);
            const agent = await HttpAgent.create({...agentConfig(connection), identity: new AnonymousIdentity()});
            const id = Principal.fromText(target);
            output.textContent='Waiting for reply…';
            let bytes;
            if(row.mode==='update') bytes=(await agent.update(id,{methodName:row.name,arg})).reply;
            else {
              const reply=await agent.query(id,{methodName:row.name,arg});
              if(reply.status!=='replied') throw Error(reply.reject_message);
              bytes=reply.reply.arg;
            }
            output.textContent = jsonText(codec.decodeResponse(new Uint8Array(bytes)));
            record.finish('Reply', output.textContent);
          } catch(e) {
            output.textContent = String(e);
            record.finish('Error', output.textContent);
          } finally {call.disabled=false;}
        };
        card.append(call,output);
      } catch(e) {card.append(node('p',String(e)));}
    });
  }
  filterMethods();
}

function load(id:string, receive:(value:any)=>void) {
  const input=element(id) as HTMLInputElement;
  input.onchange=async()=>{
    try {
      for(const f of input.files ?? []) {
        if(f.size > 16*1024*1024) throw Error('File exceeds 16 MiB.');
        receive(JSON.parse(await f.text()));
      }
      notice.textContent='';names();
    } catch(e) {notice.textContent=String(e);}
    input.value='';
  };
}
load('connection',c=>{
  agentConfig(c);
  if(!c.canisters || typeof c.canisters!=='object') throw Error('Missing canister map.');
  for(const p of Object.values(c.canisters)) Principal.fromText(String(p));
  const sameFleet = c.app === connection?.app && c.fleet === connection?.fleet
    && c.gateway === connection?.gateway && String(c.root_key) === String(connection?.root_key)
    && Object.keys({...connection?.canisters,...c.canisters}).every(slot => c.canisters[slot] === connection?.canisters?.[slot]);
  connection=c;
  if (sameFleet) return;
  resetHistory();
  application.hidden = true;
  application.removeAttribute("href");
  // A manually selected fleet must supply its own contracts and export modes.
  for(const actor of Object.keys(methods)) delete methods[actor];
  inventory={}; imported.clear();
});
load('contracts',m=>{
  if(m.schemas && m.endpoint) {
    if(!actors.value) throw Error('Select a canister first.');
    const registry=imported.get(actors.value) ?? new Map();
    const limits=(x:any)=>({...x.payload_limits,bytes:x.payload_limits.bytes+11});
    registry.set(m.endpoint,{id:m.id,schemas:m.schemas,request:limits(m.request),response:limits(m.response)});
    imported.set(actors.value,registry);
  } else {
    for(const actor of Object.values<any>(m)) for(const endpoint of Object.values<any>(actor))
      if(!endpoint.request?.schema?.Root || !endpoint.reply?.schema?.Root) throw Error('Expected a Canic contracts.json inventory.');
    inventory=m;
  }
});
actors.onchange = render;
search.oninput = filterMethods;
modeFilter.onchange = filterMethods;
names();
