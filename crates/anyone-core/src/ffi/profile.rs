use super::*;
use crate::{agents::AgentKind, profile};
use std::ffi::c_void;

#[repr(u32)]
#[derive(Clone, Copy)]
pub enum AnyoneProfileField {
    AnyoneProfileAgentKind = 0,
    AnyoneProfileName = 1,
    AnyoneProfileModel = 2,
    AnyoneProfileEffort = 3,
    AnyoneProfileExtraArgs = 4,
    AnyoneProfileExtraEnv = 5,
    AnyoneProfileOptionAsAlt = 6,
}

const EDITABLE_FIELDS: [(AnyoneProfileField, profile::Field); 6] = [
    (AnyoneProfileField::AnyoneProfileName, profile::Field::Name),
    (
        AnyoneProfileField::AnyoneProfileModel,
        profile::Field::Model,
    ),
    (
        AnyoneProfileField::AnyoneProfileEffort,
        profile::Field::Effort,
    ),
    (
        AnyoneProfileField::AnyoneProfileExtraArgs,
        profile::Field::ExtraArgs,
    ),
    (
        AnyoneProfileField::AnyoneProfileExtraEnv,
        profile::Field::ExtraEnv,
    ),
    (
        AnyoneProfileField::AnyoneProfileOptionAsAlt,
        profile::Field::OptionAsAlt,
    ),
];

#[repr(C)]
pub struct AnyoneProfileForm {
    pub name: AnyoneText,
    pub model: AnyoneText,
    pub effort: AnyoneText,
    pub extra_args: AnyoneText,
    /// Preset overrides may contain secrets. Do not log.
    pub extra_env: AnyoneText,
    pub option_as_alt: AnyoneText,
}

#[repr(C)]
pub struct AnyoneProfileError {
    pub field: AnyoneProfileField,
    pub reason: AnyoneText,
}

#[repr(C)]
pub struct AnyoneProfileValidation {
    /// Valid fields are normalized even when another field fails validation.
    pub normalized: AnyoneProfileForm,
    /// Empty if model, effort or extra arguments are invalid.
    pub preview: AnyoneText,
    pub errors: *const AnyoneProfileError,
    pub error_count: usize,
}

/// One built-in model (or, with `effort`, effort) suggestion for an agent
/// kind, borrowed for the lifetime of the process. Returns an empty string past
/// the end of the list or for an unknown kind. agy model IDs end in their level.
///
/// # Safety
/// `kind` must be readable for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_profile_suggestion(
    kind: AnyoneText,
    effort: bool,
    index: usize,
) -> AnyoneText {
    let empty = AnyoneText::borrowed("");
    boundary(empty, || {
        // SAFETY: the caller lends kind for this call.
        let Some(kind) = unsafe { workspace::text(kind) }
            .ok()
            .and_then(AgentKind::parse)
        else {
            return empty;
        };
        let list = if effort {
            profile::effort_suggestions(kind)
        } else {
            profile::model_suggestions(kind)
        };
        AnyoneText::borrowed(list.get(index).copied().unwrap_or_default())
    })
}

/// Pure synchronous validation. Valid input returns AnyoneOk. Field errors
/// return AnyoneInvalidArgument with details in the synchronous callback.
///
/// # Safety
/// All text ranges must be readable for the call. The callback must not unwind
/// or keep pointers to the result or any of its fields after returning.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_profile_validate(
    kind: AnyoneText,
    form: AnyoneProfileForm,
    callback: Option<unsafe extern "C" fn(*mut c_void, *const AnyoneProfileValidation)>,
    ctx: *mut c_void,
) -> AnyoneStatus {
    // SAFETY: caller lends text and callback until the synchronous return.
    unsafe { validate_form(kind, form, None, callback, ctx) }
}

/// Validates the same one-off choice the workspace will apply to its copy.
///
/// # Safety
/// Same borrowing rules as anyone_profile_validate, including model and effort.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_profile_validate_pick(
    kind: AnyoneText,
    saved: AnyoneProfileForm,
    model: AnyoneText,
    effort: AnyoneText,
    callback: Option<unsafe extern "C" fn(*mut c_void, *const AnyoneProfileValidation)>,
    ctx: *mut c_void,
) -> AnyoneStatus {
    // SAFETY: caller lends text and callback until the synchronous return.
    unsafe { validate_form(kind, saved, Some((model, effort)), callback, ctx) }
}

unsafe fn validate_form(
    kind: AnyoneText,
    form: AnyoneProfileForm,
    pick: Option<(AnyoneText, AnyoneText)>,
    callback: Option<unsafe extern "C" fn(*mut c_void, *const AnyoneProfileValidation)>,
    ctx: *mut c_void,
) -> AnyoneStatus {
    use AnyoneStatus::*;
    boundary(AnyoneSystemError, || {
        let Some(callback) = callback else {
            return AnyoneInvalidArgument;
        };
        // SAFETY: the caller lends every input and the callback for this call.
        let read = |text| unsafe { workspace::text(text) };
        let raw = [
            form.name,
            form.model,
            form.effort,
            form.extra_args,
            form.extra_env,
            form.option_as_alt,
        ];
        let (Ok(kind), [Ok(name), Ok(model), Ok(effort), Ok(args), Ok(env), Ok(alt)]) =
            (read(kind), raw.map(read))
        else {
            return AnyoneInvalidArgument;
        };
        let Some(kind) = AgentKind::parse(kind) else {
            let empty = AnyoneText::borrowed("");
            let error = AnyoneProfileError {
                field: AnyoneProfileField::AnyoneProfileAgentKind,
                reason: AnyoneText::borrowed(crate::profile::UNKNOWN_KIND),
            };
            let result = AnyoneProfileValidation {
                normalized: AnyoneProfileForm {
                    name: empty,
                    model: empty,
                    effort: empty,
                    extra_args: empty,
                    extra_env: empty,
                    option_as_alt: empty,
                },
                preview: empty,
                errors: &error,
                error_count: 1,
            };
            // SAFETY: all output data is live until the callback returns.
            unsafe { callback(ctx, &result) };
            return AnyoneInvalidArgument;
        };
        let values = [name, model, effort, args, env, alt];
        let (mut fields, mut errors) = profile::validate(
            kind,
            std::array::from_fn(|i| (EDITABLE_FIELDS[i].1, values[i])),
        );
        if let Some((model, effort)) = pick {
            let (Ok(model), Ok(effort)) = (read(model), read(effort)) else {
                return AnyoneInvalidArgument;
            };
            if let Err(error) = profile::apply_pick(kind, &mut fields, model, effort) {
                errors.push(error);
            }
        }
        let launch = &fields.launch;
        let args = profile::args_text(launch).unwrap_or_default();
        let env = profile::env_text(launch).unwrap_or_default();
        let preview = if errors.iter().any(|error| {
            matches!(
                error.field,
                profile::Field::Model | profile::Field::Effort | profile::Field::ExtraArgs
            )
        }) {
            String::new()
        } else {
            profile::preview(kind, launch)
        };
        let borrowed = errors
            .iter()
            .map(|error| AnyoneProfileError {
                field: EDITABLE_FIELDS
                    .iter()
                    .find(|(_, field)| *field == error.field)
                    .unwrap()
                    .0,
                reason: AnyoneText::borrowed(&error.reason),
            })
            .collect::<Vec<_>>();
        let result = AnyoneProfileValidation {
            normalized: AnyoneProfileForm {
                name: AnyoneText::borrowed(&fields.name),
                model: AnyoneText::borrowed(launch.model.as_deref().unwrap_or_default()),
                effort: AnyoneText::borrowed(launch.effort.as_deref().unwrap_or_default()),
                extra_args: AnyoneText::borrowed(&args),
                extra_env: AnyoneText::borrowed(&env),
                option_as_alt: AnyoneText::borrowed(&launch.option_as_alt),
            },
            preview: AnyoneText::borrowed(&preview),
            errors: borrowed.as_ptr(),
            error_count: borrowed.len(),
        };
        // SAFETY: all output data is live until the callback returns.
        unsafe { callback(ctx, &result) };
        if errors.is_empty() {
            AnyoneOk
        } else {
            AnyoneInvalidArgument
        }
    })
}

/// Queues a new preset copied from the same kind's default, if present. Its
/// row id is delivered via the AnyoneWorkspaceProfile outcome.
///
/// # Safety
/// Pass a live workspace or NULL, readable kind and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_add_profile(
    ws: *const AnyoneWorkspace,
    kind: AnyoneText,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle, request output and kind for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.add_profile(workspace::text(kind)?.into())
        })
    }
}

/// Queues an edit to one field of a preset. The state worker validates it
/// against the preset's stored kind. Kind, default and ordering are immutable
/// through this command.
///
/// # Safety
/// Pass a live workspace or NULL, readable value and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_update_profile(
    ws: *const AnyoneWorkspace,
    id: i64,
    field: u32,
    value: AnyoneText,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle, request output and value for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            let (_, field) = EDITABLE_FIELDS
                .iter()
                .find(|(code, _)| *code as u32 == field)
                .ok_or(state::Error::Invalid)?;
            ws.update_profile(id, *field, workspace::text(value)?.into())
        })
    }
}

/// Queues preset deletion and promotes its successor if required.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_remove_profile(
    ws: *const AnyoneWorkspace,
    id: i64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.remove_profile(id)) }
}

/// Queues selection of the default preset for its kind.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_set_default_profile(
    ws: *const AnyoneWorkspace,
    id: i64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.set_default_profile(id)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Received {
        name: String,
        args: String,
        env: String,
        preview: String,
        errors: Vec<(u32, String)>,
    }

    unsafe extern "C" fn receive(ctx: *mut c_void, result: *const AnyoneProfileValidation) {
        // SAFETY: the test lends the slot and the callback borrows live result data.
        unsafe {
            let result = &*result;
            let copy = |range| workspace::text(range).unwrap().to_owned();
            let errors = input(result.errors, result.error_count).unwrap();
            *ctx.cast::<Received>() = Received {
                name: copy(result.normalized.name),
                args: copy(result.normalized.extra_args),
                env: copy(result.normalized.extra_env),
                preview: copy(result.preview),
                errors: errors
                    .iter()
                    .map(|e| (e.field as u32, copy(e.reason)))
                    .collect(),
            };
        }
    }

    #[test]
    fn validation_returns_copied_normalized_form_preview_and_field_reasons() {
        use AnyoneProfileField::*;
        use AnyoneStatus::*;
        let mut result = Received::default();
        let context = std::ptr::from_mut(&mut result).cast();
        let text = AnyoneText::borrowed;
        let form = |name, args, env| AnyoneProfileForm {
            name: text(name),
            model: text("gpt-6.2-sol"),
            effort: text("high"),
            extra_args: text(args),
            extra_env: text(env),
            option_as_alt: text("true"),
        };
        // SAFETY: all pointers and the context live until each synchronous call returns.
        unsafe {
            assert_eq!(
                anyone_profile_validate(
                    text("codex"),
                    form(" test ", r#"--no-daemon "two words""#, "Z=z\nA=a"),
                    Some(receive),
                    context
                ),
                AnyoneOk
            );
            assert_eq!(result.name, "test");
            assert_eq!(result.args, "--no-daemon 'two words'");
            assert_eq!(result.env, "A=a\nZ=z");
            assert_eq!(
                result.preview,
                r#"codex -m gpt-6.2-sol -c 'model_reasoning_effort="high"' --no-daemon 'two words'"#
            );
            assert!(result.errors.is_empty());
            assert_eq!(
                anyone_profile_validate(
                    text("codex"),
                    form("test", "'", "TERM=fixture-secret"),
                    Some(receive),
                    context
                ),
                AnyoneInvalidArgument
            );
            assert!(result.preview.is_empty());
            assert_eq!(
                result.errors[0],
                (AnyoneProfileExtraArgs as u32, "单引号未闭合。".into())
            );
            assert_eq!(result.errors[1].0, AnyoneProfileExtraEnv as u32);
            assert!(!result.errors[1].1.contains("fixture-secret"));
            assert_eq!(
                anyone_profile_validate(
                    text("pi"),
                    form("test", "--api-key=fixture-secret", ""),
                    Some(receive),
                    context
                ),
                AnyoneInvalidArgument
            );
            assert!(result.preview.is_empty() && result.args.is_empty());
            assert_eq!(result.errors[0].0, AnyoneProfileExtraArgs as u32);
            assert!(result.errors[0].1.contains("--api-key"));
            assert!(!result.errors[0].1.contains("fixture-secret"));
            assert_eq!(
                anyone_profile_validate(
                    text("unknown"),
                    form("test", "", ""),
                    Some(receive),
                    context
                ),
                AnyoneInvalidArgument
            );
            assert_eq!(result.errors[0].0, AnyoneProfileAgentKind as u32);
            assert_eq!(
                anyone_profile_validate(text("codex"), form("test", "", ""), None, context),
                AnyoneInvalidArgument
            );
        }
    }
}
