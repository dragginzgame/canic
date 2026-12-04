//! Registry-local bindings from application project keys to installed children.
use super::payment::registry_request_key;
use super::{Allocation, Key, Placement, client, payment::AcquireError};
use ic_platform_types::Principal;
use ic_storage::{DefaultMemoryImpl, MemoryRuntime, StableKey, adapter::StableBTreeMap};
use std::cell::RefCell;

type Projects = StableBTreeMap<Key, (u32, [u8; 32], [u8; 30])>;
thread_local! {
    static PROJECTS: RefCell<Option<(Principal, Projects)>> = const { RefCell::new(None) };
}

/// Open the registry's own lease on install or upgrade.
/// # Panics
/// Requires an admitted lease and the matching Storage lifecycle.
pub fn open(runtime: &MemoryRuntime<DefaultMemoryImpl>, key: &str, root: Principal, fresh: bool) {
    let lease = runtime
        .open_memory(&StableKey::parse(key).expect("registry key"))
        .expect("registry lease");
    PROJECTS.set(Some((
        root,
        if fresh {
            Projects::create(lease)
        } else {
            Projects::load(lease)
        },
    )));
}

// Older rows used only the length byte (at most 29) and predate request verification.
const VERIFIED: u8 = 0x80;
enum Binding {
    Missing,
    NeedsObservation,
    Verified(Placement),
}

fn binding(key: &Key) -> (Principal, Binding) {
    PROJECTS.with_borrow(|rows| {
        let (root, rows) = rows.as_ref().expect("open registry");
        let binding = match rows.get(key) {
            None => Binding::Missing,
            Some((_, _, principal)) if principal[0] & VERIFIED == 0 => Binding::NeedsObservation,
            Some((slot, generation, principal)) => Binding::Verified(Placement::Assigned(
                Allocation { slot, generation },
                Principal::from_slice(&principal[1..=usize::from(principal[0] & !VERIFIED)])
                    .to_text(),
            )),
        };
        (*root, binding)
    })
}

fn retain(key: Key, result: Placement) -> Placement {
    if let Some((allocation, principal)) = result
        .assigned_target()
        .expect("invalid Root child principal")
    {
        let bytes = principal.as_slice();
        let mut encoded = [0; 30];
        encoded[0] = VERIFIED | u8::try_from(bytes.len()).expect("principal length");
        encoded[1..=bytes.len()].copy_from_slice(bytes);
        let value = (allocation.slot, allocation.generation, encoded);
        PROJECTS.with_borrow_mut(|rows| {
            let (_, rows) = rows.as_mut().expect("open registry");
            if let Some(old) = rows.get(&key).filter(|row| row.2[0] & VERIFIED != 0) {
                assert_eq!(old, value, "registry child changed");
            } else {
                rows.insert(key, value);
            }
        });
    }
    if let Binding::Verified(child) = binding(&key).1 {
        child
    } else {
        result
    }
}

/// Return the registry’s permanent binding or request its original creation from Root.
/// # Errors
/// Preserves the original acquisition failure. Retrying the same key uses the same request identity.
/// # Panics
/// Requires an opened registry. Conflicting installation evidence traps before replacement.
pub async fn assign_instance(key: Key) -> Result<Placement, AcquireError> {
    resolve(key, true).await
}

/// Resolve a completed local claim, or observe its original creation without charging cycles.
/// # Errors
/// Preserves a failed observation of a still unresolved claim.
/// # Panics
/// Requires an opened registry and a valid immutable child binding.
pub async fn lookup_instance(key: Key) -> Result<Placement, AcquireError> {
    resolve(key, false).await
}

async fn resolve(key: Key, acquire: bool) -> Result<Placement, AcquireError> {
    let (root, cached) = binding(&key);
    let request = registry_request_key(&key);
    let result = match cached {
        Binding::Verified(child) => return Ok(child),
        Binding::Missing if acquire => client::acquire_instance(root, request).await?,
        Binding::Missing | Binding::NeedsObservation => {
            client::lookup_placement(root, &super::Lookup::Instance(request)).await?
        }
    };
    Ok(retain(key, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_cached_child_requires_observation_before_reuse() {
        let memory = DefaultMemoryImpl::default();
        let root = Principal::from_slice(&[7, 1]);
        let key = [42; 32];
        let lease = "test.projects.v1";
        let runtime = crate::storage::bootstrap(memory.clone(), true, "test", &[lease], 256);
        open(&runtime, lease, root, true);
        PROJECTS.with_borrow_mut(|state| {
            let mut principal = [0; 30];
            principal[..3].copy_from_slice(&[2, 11, 1]);
            state
                .as_mut()
                .unwrap()
                .1
                .insert(key, (3, [3; 32], principal));
        });
        PROJECTS.set(None);
        drop(runtime);
        let runtime = crate::storage::bootstrap(memory.clone(), false, "test", &[lease], 256);
        open(&runtime, lease, root, false);
        assert!(matches!(binding(&key).1, Binding::NeedsObservation));
        assert_eq!(retain(key, Placement::Unknown), Placement::Unknown);
        assert!(matches!(binding(&key).1, Binding::NeedsObservation));
        let original = Placement::Assigned(
            Allocation {
                slot: 4,
                generation: [4; 32],
            },
            Principal::from_slice(&[12, 1]).to_text(),
        );
        assert_eq!(retain(key, original.clone()), original);
        PROJECTS.set(None);
        drop(runtime);
        let runtime = crate::storage::bootstrap(memory, false, "test", &[lease], 256);
        open(&runtime, lease, root, false);
        assert!(matches!(binding(&key).1, Binding::Verified(p) if p == original));
    }
}
