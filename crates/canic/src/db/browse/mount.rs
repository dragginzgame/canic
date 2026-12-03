//! Expand the engine adapter against the mounting application's IC DB version.

/// Mount one read-only Explorer query. The session function returns the app's
/// attached IC DB canister session. The policy lists allowed fields per entity.
/// An optional `limits` expression can lower the default page sizes.
#[macro_export]
macro_rules! mount_db_browse {
    (session = $session:path, authorize = $guard:path, policy = $policy:expr $(, limits = $limits:expr)? $(,)?) => {
        const _: () = {
            use $crate::__private::runtime;
            use $crate::db::browse::{Browse, Cell, Page, Refusal, Request, PAGE_LIMITS};
            use $crate::method::{Contract, fail};
            use $crate::db::browse::encode;
            use ::ic_db::{BrowseFrom, BrowseValue, FieldType, IndexValue, QueryCursor, TypeBody};

            fn admit() -> Result<(), String> {
                $guard(runtime::system::caller())
            }

            fn read<C: ::ic_db::CompiledCanister>(
                db: ::ic_db::CanisterSession<C>,
                req: Request,
                policy: &[::ic_db::BrowseStore<'_>],
                limits: $crate::db::browse::PageLimits,
            ) -> Result<Page, Refusal> {
                if req.rows == 0
                    || req.rows > limits.rows.min(PAGE_LIMITS.rows)
                    || req.bytes < 4
                    || req.bytes > limits.bytes.min(PAGE_LIMITS.bytes)
                {
                    return Err(Refusal::Limit);
                }
                if req.after.is_some() && req.key.is_some() {
                    return Err(Refusal::InvalidPosition);
                }
                let after = req
                    .after
                    .as_ref()
                    .map(|c| QueryCursor::from_bytes(c.as_slice()))
                    .transpose()
                    .map_err(|_| Refusal::InvalidCursor)?;
                let keys;
                let start = if let Some(parts) = &req.key {
                    // Check exposure before consulting the compiled schema for key types.
                    if !policy
                        .iter()
                        .any(|s| s.key == req.store && s.entities.iter().any(|e| e.entity == req.entity))
                    {
                        return Err(Refusal::UnknownEntity);
                    }
                    let store = C::STORES
                        .iter()
                        .find(|s| s.key == req.store)
                        .ok_or(Refusal::UnknownEntity)?;
                    let schema = (store.schema)();
                    let entity = schema
                        .entities()
                        .iter()
                        .find(|e| e.name == req.entity)
                        .ok_or(Refusal::UnknownEntity)?;
                    if parts.len() != entity.primary_key.len() {
                        return Err(Refusal::InvalidPosition);
                    }
                    keys = entity
                        .primary_key
                        .iter()
                        .zip(parts)
                        .map(|(name, text)| {
                            let field = entity
                                .fields
                                .iter()
                                .find(|f| f.name == *name)
                                .ok_or(Refusal::Unavailable)?;
                            key(field.value, text)
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    BrowseFrom::Key(&keys)
                } else {
                    BrowseFrom::After(after.as_ref())
                };
                let page = db
                    .browse_page(
                        policy,
                        &req.store,
                        &req.entity,
                        start,
                        req.rows.into(),
                        req.bytes.into(),
                    )
                    .map_err(|error| match error {
                        ::ic_db::Error::UnknownEntity => Refusal::UnknownEntity,
                        ::ic_db::Error::InvalidCursor => Refusal::InvalidCursor,
                        ::ic_db::Error::Limit => Refusal::Limit,
                        ::ic_db::Error::InvalidOperand => Refusal::InvalidPosition,
                        _ => Refusal::Unavailable,
                    })?;
                let rows = page
                    .rows()
                    .map(|row| {
                        row.map_err(|_| Refusal::Unavailable)?
                            .into_iter()
                            .zip(page.columns())
                            .map(|(v, f)| cell(v, f.value))
                            .collect()
                    })
                    .collect::<Result<_, _>>()?;
                Ok(Page {
                    rows,
                    columns: page.columns().iter().map(|f| f.name.to_owned()).collect(),
                    fingerprint: $crate::db::browse::hex(&page.fingerprint, ""),
                    next: page
                        .next
                        .map(|c| $crate::db::CursorBytes::new(c.to_bytes()))
                        .transpose()
                        .map_err(|_| Refusal::Limit)?,
                })
            }
            fn key(ty: FieldType, text: &str) -> Result<IndexValue<'static>, Refusal> {
                fn parse<T: std::str::FromStr>(
                    text: &str, wrap: fn(T) -> IndexValue<'static>,
                ) -> Result<IndexValue<'static>, Refusal> {
                    text.parse().map(wrap).map_err(|_| Refusal::InvalidPosition)
                }
                match ty {
                    FieldType::Int8 => parse(text, IndexValue::Int8),
                    FieldType::Int16 => parse(text, IndexValue::Int16),
                    FieldType::Int32 => parse(text, IndexValue::Int32),
                    FieldType::Int64 => parse(text, IndexValue::Int64),
                    FieldType::Int128 => parse(text, IndexValue::Int128),
                    FieldType::Nat8 => parse(text, IndexValue::Nat8),
                    FieldType::Nat16 => parse(text, IndexValue::Nat16),
                    FieldType::Nat32 => parse(text, IndexValue::Nat32),
                    FieldType::Nat64 => parse(text, IndexValue::Nat64),
                    FieldType::Nat128 => parse(text, IndexValue::Nat128),
                    FieldType::Timestamp => parse(text, |millis| IndexValue::Timestamp(::ic_db::Timestamp::from_millis(millis))),
                    FieldType::Named(link) => {
                        let definition = (link.definition)();
                        let TypeBody::Enum(variants) = &definition.body else {
                            return Err(Refusal::Unavailable);
                        };
                        let ordinal = variants.iter().position(|v| v.name == text)
                            .and_then(|index| u8::try_from(index).ok()).ok_or(Refusal::InvalidPosition)?;
                        Ok(IndexValue::UnitEnum { definition, ordinal })
                    }
                    FieldType::U256 => parse(text, IndexValue::U256),
                    FieldType::Principal => parse(text, IndexValue::Principal),
                    FieldType::Account => parse(text, IndexValue::Account),
                    FieldType::Ulid => parse(text, IndexValue::Ulid),
                    FieldType::Subaccount => {
                        let mut value = [0; 32];
                        if text.len() != 64 || !text.is_ascii() {
                            return Err(Refusal::InvalidPosition);
                        }
                        for (i, byte) in value.iter_mut().enumerate() {
                            *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16)
                                .map_err(|_| Refusal::InvalidPosition)?;
                        }
                        Ok(IndexValue::Subaccount(value))
                    }
                    _ => Err(Refusal::Unavailable),
                }
            }
            fn cell(v: BrowseValue<'_>, mut ty: FieldType) -> Result<Cell, Refusal> {
                while let FieldType::Named(link) = ty {
                    if let TypeBody::Wrapped(inner) = (link.definition)().body {
                        ty = inner;
                    } else {
                        break;
                    }
                }
                let named = if let FieldType::Named(link) = ty {
                    Some(&(link.definition)().body)
                } else {
                    None
                };
                let mismatch = || Refusal::Unavailable;
                Ok(match v {
                    BrowseValue::Truncated => Cell::Truncated,
                    BrowseValue::Scalar(IndexValue::Absent) => Cell::Absent,
                    BrowseValue::Scalar(value) => Cell::Scalar(scalar(value)?),
                    BrowseValue::Sequence(items) => {
                        let item = match (ty, named) {
                            (FieldType::List { item, .. }, _) => *item,
                            (_, Some(TypeBody::Set { item, .. })) => *item,
                            _ => return Err(mismatch()),
                        };
                        Cell::Sequence(
                            items
                                .into_iter()
                                .map(|v| cell(v, item))
                                .collect::<Result<_, _>>()?,
                        )
                    }
                    BrowseValue::Map(items) => {
                        let Some(TypeBody::Map { key, value, .. }) = named else {
                            return Err(mismatch());
                        };
                        Cell::Map(
                            items
                                .into_iter()
                                .map(|(k, v)| Ok((cell(k, *key)?, cell(v, value.value)?)))
                                .collect::<Result<_, Refusal>>()?,
                        )
                    }
                    BrowseValue::Record(items) => {
                        let Some(TypeBody::Record(fields)) = named else {
                            return Err(mismatch());
                        };
                        Cell::Record(
                            items
                                .into_iter()
                                .zip(*fields)
                                .map(|(v, f)| Ok((f.name.into(), cell(v, f.value)?)))
                                .collect::<Result<_, Refusal>>()?,
                        )
                    }
                    BrowseValue::Variant(name, payload) => {
                        let Some(TypeBody::Enum(variants)) = named else {
                            return Err(mismatch());
                        };
                        let payload = payload
                            .map(|v| {
                                let p = variants
                                    .iter()
                                    .find(|a| a.name == name)
                                    .and_then(|a| a.payload)
                                    .ok_or_else(mismatch)?;
                                cell(*v, p.value).map(Box::new)
                            })
                            .transpose()?;
                        Cell::Variant(name.into(), payload)
                    }
                    _ => return Err(mismatch()),
                })
            }
            fn scalar(value: IndexValue<'_>) -> Result<String, Refusal> {
                Ok(match value {
                    IndexValue::Int8(v) => v.to_string(),
                    IndexValue::Int16(v) => v.to_string(),
                    IndexValue::Int32(v) => v.to_string(),
                    IndexValue::Int64(v) => v.to_string(),
                    IndexValue::Int128(v) => v.to_string(),
                    IndexValue::Nat8(v) => v.to_string(),
                    IndexValue::Nat16(v) => v.to_string(),
                    IndexValue::Nat32(v) => v.to_string(),
                    IndexValue::Nat64(v) => v.to_string(),
                    IndexValue::Nat128(v) => v.to_string(),
                    IndexValue::U256(v) => v.to_string(),
                    IndexValue::Date(v) => v.to_string(),
                    IndexValue::Principal(v) => v.to_string(),
                    IndexValue::Account(v) => v.to_string(),
                    IndexValue::Ulid(v) => v.to_string(),
                    IndexValue::Decimal(v) => v.to_string(),
                    IndexValue::Float32(v) => v.to_string(),
                    IndexValue::Float64(v) => v.to_string(),
                    IndexValue::Text(v) => v.to_string(),
                    IndexValue::Bool(v) => v.to_string(),
                    IndexValue::Blob(v) => $crate::db::browse::hex(v, "0x"),
                    IndexValue::Subaccount(v) => $crate::db::browse::hex(&v, ""),
                    IndexValue::Timestamp(v) => v.as_millis().to_string(),
                    IndexValue::Duration(v) => v.as_millis().to_string(),
                    _ => return Err(Refusal::Unavailable),
                })
            }

            $crate::__canic_builtin! {
                wire, Browse::ID, (Browse::REQUEST, Browse::REPLY), runtime::query, "canic_db_browse", (
                    runtime = runtime, guard = admit, decode = Browse::decode_request,
                    max_bytes = Browse::REQUEST.bytes, on_error = fail, encode = encode,
                ),
                [] fn browse(request: Request) -> Result<Page, Refusal> {
                    let limits = $crate::mount_db_browse!(@limits $($limits)?);
                    read($session(), request, $policy, limits)
                }
            }
        };
    };
    (@limits) => { $crate::db::browse::PAGE_LIMITS };
    (@limits $limits:expr) => { $limits };
}
