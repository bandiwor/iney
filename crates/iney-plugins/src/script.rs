//! Pure-Rust sandboxed **Rhai** scripting host for user plugins (`0` C/C++ dependencies,
//! pre-compiled AST, operation/depth/string limits, zero per-frame execution overhead).

#[cfg(feature = "rhai-script")]
use std::cell::RefCell;
use std::collections::BTreeMap;
#[cfg(feature = "rhai-script")]
use std::sync::{Arc, OnceLock};

use crate::value::PluginValue;

/// Diagnostic returned by a Rhai plugin's optional `on_analyze(text, lang, ctx)` hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptDiagnostic {
    pub line: usize,
    pub col: usize,
    pub is_error: bool,
    pub message: String,
}

/// Toast notification requested by a plugin script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptToast {
    Info(String),
    Warning(String),
    Danger(String),
}

/// Collected side-effects emitted during a single sandboxed Rhai hook invocation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptEffects {
    pub state_updates: Vec<(String, PluginValue)>,
    pub toasts: Vec<ScriptToast>,
    pub logs: Vec<String>,
    pub replace_editor_text: Option<String>,
    pub insert_editor_text: Option<String>,
    pub open_path: Option<(String, Option<usize>)>,
}

/// Read-only snapshot passed into Rhai hooks as the `ctx` map argument.
#[derive(Debug, Clone, Default)]
pub struct ScriptContext {
    pub plugin_id: String,
    pub workspace_root: Option<String>,
    pub active_file: Option<String>,
    pub active_text: Option<String>,
    pub active_selection: Option<String>,
    pub target_path: Option<String>,
    pub settings: BTreeMap<String, PluginValue>,
    pub state: BTreeMap<String, PluginValue>,
}

#[cfg(feature = "rhai-script")]
struct ActiveCall {
    effects: ScriptEffects,
    state: BTreeMap<String, PluginValue>,
    settings: BTreeMap<String, PluginValue>,
}

#[cfg(feature = "rhai-script")]
thread_local! {
    static ACTIVE_CALL: RefCell<Option<ActiveCall>> = const { RefCell::new(None) };
}

#[cfg(feature = "rhai-script")]
struct ActiveCallGuard {
    prev: Option<ActiveCall>,
}

#[cfg(feature = "rhai-script")]
impl ActiveCallGuard {
    fn enter(ctx: &ScriptContext) -> Self {
        let next = ActiveCall {
            effects: ScriptEffects::default(),
            state: ctx.state.clone(),
            settings: ctx.settings.clone(),
        };
        let prev = ACTIVE_CALL.with(|cell| cell.borrow_mut().replace(next));
        Self { prev }
    }

    fn finish(mut self) -> ScriptEffects {
        let prev = self.prev.take();
        let finished = ACTIVE_CALL.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), prev));
        finished.map_or_else(ScriptEffects::default, |c| c.effects)
    }
}

#[cfg(feature = "rhai-script")]
impl Drop for ActiveCallGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        let _ = ACTIVE_CALL.try_with(|cell| {
            *cell.borrow_mut() = prev;
        });
    }
}

#[cfg(feature = "rhai-script")]
fn shared_engine() -> &'static rhai::Engine {
    static ENGINE: OnceLock<rhai::Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut engine = rhai::Engine::new();
        // Sandbox limits: prevent infinite loops, stack overflows, or runaway allocations.
        engine.set_max_operations(300_000);
        engine.set_max_expr_depths(48, 32);
        engine.set_max_call_levels(32);
        engine.set_max_string_size(4 * 1024 * 1024);
        engine.set_max_array_size(65_536);
        engine.set_max_map_size(16_384);

        // Host API registered ONCE process-wide; reads/writes the active thread-local call frame
        // with zero Mutex contention and zero per-plugin Engine allocation.
        engine.register_fn("state_set", |key: &str, val: rhai::Dynamic| {
            let pv = PluginValue::from_rhai(val);
            ACTIVE_CALL.with(|cell| {
                if let Some(ref mut active) = *cell.borrow_mut() {
                    active.state.insert(key.to_owned(), pv.clone());
                    active.effects.state_updates.push((key.to_owned(), pv));
                }
            });
        });
        engine.register_fn("state_get", |key: &str| -> rhai::Dynamic {
            ACTIVE_CALL.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .and_then(|a| a.state.get(key))
                    .map_or(rhai::Dynamic::UNIT, PluginValue::to_rhai)
            })
        });
        engine.register_fn("setting_get", |key: &str| -> rhai::Dynamic {
            ACTIVE_CALL.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .and_then(|a| a.settings.get(key))
                    .map_or(rhai::Dynamic::UNIT, PluginValue::to_rhai)
            })
        });
        engine.register_fn("toast_info", |msg: &str| {
            ACTIVE_CALL.with(|cell| {
                if let Some(ref mut active) = *cell.borrow_mut() {
                    active
                        .effects
                        .toasts
                        .push(ScriptToast::Info(msg.to_owned()));
                }
            });
        });
        engine.register_fn("toast_warn", |msg: &str| {
            ACTIVE_CALL.with(|cell| {
                if let Some(ref mut active) = *cell.borrow_mut() {
                    active
                        .effects
                        .toasts
                        .push(ScriptToast::Warning(msg.to_owned()));
                }
            });
        });
        engine.register_fn("toast_error", |msg: &str| {
            ACTIVE_CALL.with(|cell| {
                if let Some(ref mut active) = *cell.borrow_mut() {
                    active
                        .effects
                        .toasts
                        .push(ScriptToast::Danger(msg.to_owned()));
                }
            });
        });
        engine.register_fn("log", |msg: &str| {
            ACTIVE_CALL.with(|cell| {
                if let Some(ref mut active) = *cell.borrow_mut() {
                    active.effects.logs.push(msg.to_owned());
                }
            });
        });
        engine.register_fn("replace_editor_text", |text: &str| {
            ACTIVE_CALL.with(|cell| {
                if let Some(ref mut active) = *cell.borrow_mut() {
                    active.effects.replace_editor_text = Some(text.to_owned());
                }
            });
        });
        engine.register_fn("insert_editor_text", |text: &str| {
            ACTIVE_CALL.with(|cell| {
                if let Some(ref mut active) = *cell.borrow_mut() {
                    active.effects.insert_editor_text = Some(text.to_owned());
                }
            });
        });
        engine.register_fn("open_file", |path: &str, line: i64| {
            ACTIVE_CALL.with(|cell| {
                if let Some(ref mut active) = *cell.borrow_mut() {
                    active.effects.open_path = Some((
                        path.to_owned(),
                        if line > 0 { Some(line as usize) } else { None },
                    ));
                }
            });
        });
        engine
    })
}

/// Pre-compiled, sandboxed Rhai script owned by a loaded plugin.
#[cfg(feature = "rhai-script")]
#[derive(Clone)]
pub struct RhaiScript {
    ast: Arc<rhai::AST>,
}

#[cfg(feature = "rhai-script")]
impl std::fmt::Debug for RhaiScript {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RhaiScript").finish_non_exhaustive()
    }
}

#[cfg(feature = "rhai-script")]
impl RhaiScript {
    /// Compiles `source` into a sandboxed [`RhaiScript`] with strict CPU/depth/memory limits.
    pub fn compile(source: &str) -> Result<Self, String> {
        let ast = shared_engine()
            .compile(source)
            .map_err(|err| format!("Rhai compile error: {err}"))?;
        Ok(Self { ast: Arc::new(ast) })
    }

    /// Returns `true` if the compiled Rhai AST defines a function named `name`.
    #[must_use]
    pub fn has_fn(&self, name: &str) -> bool {
        self.ast.iter_functions().any(|f| f.name == name)
    }

    fn build_ctx_map(ctx: &ScriptContext) -> rhai::Map {
        let mut map = rhai::Map::new();
        map.insert("plugin_id".into(), ctx.plugin_id.clone().into());
        if let Some(ref root) = ctx.workspace_root {
            map.insert("workspace_root".into(), root.clone().into());
        }
        if let Some(ref file) = ctx.active_file {
            map.insert("active_file".into(), file.clone().into());
        }
        if let Some(ref text) = ctx.active_text {
            map.insert("active_text".into(), text.clone().into());
        }
        if let Some(ref sel) = ctx.active_selection {
            map.insert("active_selection".into(), sel.clone().into());
        }
        if let Some(ref target) = ctx.target_path {
            map.insert("target_path".into(), target.clone().into());
        }
        map
    }

    /// Runs `on_load(ctx)` if defined by the script.
    pub fn call_on_load(&self, ctx: &ScriptContext) -> Result<ScriptEffects, String> {
        if !self.has_fn("on_load") {
            return Ok(ScriptEffects::default());
        }
        let guard = ActiveCallGuard::enter(ctx);
        let ctx_map = Self::build_ctx_map(ctx);
        let mut scope = rhai::Scope::new();
        let _: rhai::Dynamic = shared_engine()
            .call_fn(&mut scope, &self.ast, "on_load", (ctx_map,))
            .map_err(|e| format!("Rhai `on_load` error: {e}"))?;
        Ok(guard.finish())
    }

    /// Runs `on_unload(ctx)` if defined by the script.
    pub fn call_on_unload(&self, ctx: &ScriptContext) -> Result<ScriptEffects, String> {
        if !self.has_fn("on_unload") {
            return Ok(ScriptEffects::default());
        }
        let guard = ActiveCallGuard::enter(ctx);
        let ctx_map = Self::build_ctx_map(ctx);
        let mut scope = rhai::Scope::new();
        let _: rhai::Dynamic = shared_engine()
            .call_fn(&mut scope, &self.ast, "on_unload", (ctx_map,))
            .map_err(|e| format!("Rhai `on_unload` error: {e}"))?;
        Ok(guard.finish())
    }

    /// Runs `on_command(cmd_id, ctx)` (or a direct function named `cmd_id(ctx)`).
    pub fn call_command(
        &self,
        handler: &str,
        ctx: &ScriptContext,
    ) -> Result<ScriptEffects, String> {
        let has_direct = self.has_fn(handler);
        let has_generic = !has_direct && self.has_fn("on_command");
        if !has_direct && !has_generic {
            return Ok(ScriptEffects::default());
        }
        let guard = ActiveCallGuard::enter(ctx);
        let ctx_map = Self::build_ctx_map(ctx);
        let mut scope = rhai::Scope::new();
        if has_direct {
            let _: rhai::Dynamic = shared_engine()
                .call_fn(&mut scope, &self.ast, handler, (ctx_map,))
                .map_err(|e| format!("Rhai `{handler}` error: {e}"))?;
        } else {
            let _: rhai::Dynamic = shared_engine()
                .call_fn(
                    &mut scope,
                    &self.ast,
                    "on_command",
                    (handler.to_owned(), ctx_map),
                )
                .map_err(|e| format!("Rhai `on_command({handler})` error: {e}"))?;
        }
        Ok(guard.finish())
    }

    /// Runs `on_action(action, arg, ctx)` triggered by `@click = "action"` or `@click = "action(arg)"`
    /// in a runtime `.iney` template.
    pub fn call_action(
        &self,
        action: &str,
        arg: &str,
        ctx: &ScriptContext,
    ) -> Result<ScriptEffects, String> {
        let has_generic = self.has_fn("on_action");
        let has_direct = !has_generic && self.has_fn(action);
        if !has_generic && !has_direct {
            return Ok(ScriptEffects::default());
        }
        let guard = ActiveCallGuard::enter(ctx);
        let ctx_map = Self::build_ctx_map(ctx);
        let mut scope = rhai::Scope::new();
        if has_generic {
            let _: rhai::Dynamic = shared_engine()
                .call_fn(
                    &mut scope,
                    &self.ast,
                    "on_action",
                    (action.to_owned(), arg.to_owned(), ctx_map),
                )
                .map_err(|e| format!("Rhai `on_action({action})` error: {e}"))?;
        } else {
            let _: rhai::Dynamic = shared_engine()
                .call_fn(&mut scope, &self.ast, action, (arg.to_owned(), ctx_map))
                .map_err(|e| format!("Rhai `{action}` error: {e}"))?;
        }
        Ok(guard.finish())
    }

    /// Runs `on_before_save(text, path, ctx) -> String` if defined, returning optional transformed text.
    pub fn call_on_before_save(
        &self,
        text: &str,
        path: &str,
        ctx: &ScriptContext,
    ) -> Result<(Option<String>, ScriptEffects), String> {
        if !self.has_fn("on_before_save") {
            return Ok((None, ScriptEffects::default()));
        }
        let guard = ActiveCallGuard::enter(ctx);
        let ctx_map = Self::build_ctx_map(ctx);
        let mut scope = rhai::Scope::new();
        let ret: rhai::Dynamic = shared_engine()
            .call_fn(
                &mut scope,
                &self.ast,
                "on_before_save",
                (text.to_owned(), path.to_owned(), ctx_map),
            )
            .map_err(|e| format!("Rhai `on_before_save` error: {e}"))?;
        let effects = guard.finish();
        let next_text = ret.into_immutable_string().ok().map(Into::into);
        Ok((next_text, effects))
    }

    /// Runs `on_after_save(text, path, ctx)` (or 2-arg `on_after_save(text, path)`) if defined
    /// after the file has been written to disk.
    pub fn call_on_after_save(
        &self,
        text: &str,
        path: &str,
        ctx: &ScriptContext,
    ) -> Result<ScriptEffects, String> {
        if !self.has_fn("on_after_save") {
            return Ok(ScriptEffects::default());
        }
        let guard = ActiveCallGuard::enter(ctx);
        let ctx_map = Self::build_ctx_map(ctx);
        let mut scope = rhai::Scope::new();
        let res: Result<rhai::Dynamic, _> = shared_engine().call_fn(
            &mut scope,
            &self.ast,
            "on_after_save",
            (text.to_owned(), path.to_owned(), ctx_map),
        );
        if let Err(err) = res {
            // Allow concise 2-argument plugin hooks `fn on_after_save(text, path)`.
            let mut scope2 = rhai::Scope::new();
            let _: rhai::Dynamic = shared_engine()
                .call_fn(
                    &mut scope2,
                    &self.ast,
                    "on_after_save",
                    (text.to_owned(), path.to_owned()),
                )
                .map_err(|_| format!("Rhai `on_after_save` error: {err}"))?;
        }
        Ok(guard.finish())
    }

    /// Runs `on_analyze(text, lang, ctx) -> Array<Map>` if defined, returning custom diagnostics.
    pub fn call_on_analyze(
        &self,
        text: &str,
        lang: &str,
        ctx: &ScriptContext,
    ) -> Result<Vec<ScriptDiagnostic>, String> {
        if !self.has_fn("on_analyze") {
            return Ok(Vec::new());
        }
        let guard = ActiveCallGuard::enter(ctx);
        let ctx_map = Self::build_ctx_map(ctx);
        let mut scope = rhai::Scope::new();
        let ret: rhai::Dynamic = shared_engine()
            .call_fn(
                &mut scope,
                &self.ast,
                "on_analyze",
                (text.to_owned(), lang.to_owned(), ctx_map),
            )
            .map_err(|e| format!("Rhai `on_analyze` error: {e}"))?;
        let _ = guard.finish();
        let mut out = Vec::new();
        if let Some(arr) = ret.try_cast::<rhai::Array>() {
            for item in arr {
                if let Some(mut m) = item.try_cast::<rhai::Map>() {
                    let line = m
                        .get("line")
                        .and_then(|v| v.as_int().ok())
                        .unwrap_or(0)
                        .max(0) as usize;
                    let col = m
                        .get("col")
                        .and_then(|v| v.as_int().ok())
                        .unwrap_or(0)
                        .max(0) as usize;
                    let is_error = m
                        .remove("severity")
                        .and_then(|v| v.into_immutable_string().ok())
                        .is_none_or(|s| s.eq_ignore_ascii_case("error"));
                    let message = m
                        .remove("message")
                        .and_then(|v| v.into_immutable_string().ok())
                        .map_or_else(String::new, Into::into);
                    if !message.is_empty() {
                        out.push(ScriptDiagnostic {
                            line,
                            col,
                            is_error,
                            message,
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    /// Runs `on_lsp_init(root_dir, ctx) -> Map` if defined, producing `initializationOptions`.
    pub fn call_on_lsp_init(
        &self,
        root_dir: &str,
        ctx: &ScriptContext,
    ) -> Result<Option<PluginValue>, String> {
        if !self.has_fn("on_lsp_init") {
            return Ok(None);
        }
        let guard = ActiveCallGuard::enter(ctx);
        let ctx_map = Self::build_ctx_map(ctx);
        let mut scope = rhai::Scope::new();
        let ret: rhai::Dynamic = shared_engine()
            .call_fn(
                &mut scope,
                &self.ast,
                "on_lsp_init",
                (root_dir.to_owned(), ctx_map),
            )
            .map_err(|e| format!("Rhai `on_lsp_init` error: {e}"))?;
        let _ = guard.finish();
        if ret.is_unit() {
            Ok(None)
        } else {
            Ok(Some(PluginValue::from_rhai(ret)))
        }
    }
}

#[cfg(not(feature = "rhai-script"))]
#[derive(Debug, Clone)]
pub struct RhaiScript;

#[cfg(not(feature = "rhai-script"))]
impl RhaiScript {
    pub fn compile(_source: &str) -> Result<Self, String> {
        Err(String::from("`rhai-script` feature is disabled"))
    }

    #[must_use]
    pub const fn has_fn(&self, _name: &str) -> bool {
        false
    }

    pub fn call_on_load(&self, _ctx: &ScriptContext) -> Result<ScriptEffects, String> {
        Ok(ScriptEffects::default())
    }

    pub fn call_on_unload(&self, _ctx: &ScriptContext) -> Result<ScriptEffects, String> {
        Ok(ScriptEffects::default())
    }

    pub fn call_command(
        &self,
        _handler: &str,
        _ctx: &ScriptContext,
    ) -> Result<ScriptEffects, String> {
        Ok(ScriptEffects::default())
    }

    pub fn call_action(
        &self,
        _action: &str,
        _arg: &str,
        _ctx: &ScriptContext,
    ) -> Result<ScriptEffects, String> {
        Ok(ScriptEffects::default())
    }

    pub fn call_on_before_save(
        &self,
        _text: &str,
        _path: &str,
        _ctx: &ScriptContext,
    ) -> Result<(Option<String>, ScriptEffects), String> {
        Ok((None, ScriptEffects::default()))
    }

    pub fn call_on_after_save(
        &self,
        _text: &str,
        _path: &str,
        _ctx: &ScriptContext,
    ) -> Result<ScriptEffects, String> {
        Ok(ScriptEffects::default())
    }

    pub fn call_on_analyze(
        &self,
        _text: &str,
        _lang: &str,
        _ctx: &ScriptContext,
    ) -> Result<Vec<ScriptDiagnostic>, String> {
        Ok(Vec::new())
    }

    pub fn call_on_lsp_init(
        &self,
        _root_dir: &str,
        _ctx: &ScriptContext,
    ) -> Result<Option<PluginValue>, String> {
        Ok(None)
    }
}
