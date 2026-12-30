//! Tools, prompts and resources added and removed while the server runs.
//!
//! Both bindings drive this through [`Dynamic::apply`], by operation name with
//! JSON arguments, the same way they drive the request context. The engine
//! sends the matching `list_changed` notification to every session.

use std::sync::Arc;

use serde_json::{Value, json};
use tower_mcp::McpRouter;
use tower_mcp::registry::{
    DynamicPromptRegistry, DynamicResourceRegistry, DynamicResourceTemplateRegistry,
    DynamicToolRegistry,
};

use crate::{BuildError, HostRef, bad, build_prompt, build_resource, build_template, build_tool};

/// The registries of a server built with `dynamic: true`. Cheap to clone.
#[derive(Clone)]
pub struct Dynamic {
    host: HostRef,
    tools: Option<DynamicToolRegistry>,
    prompts: Option<DynamicPromptRegistry>,
    // Resources and templates share one capability, so they come together.
    resources: Option<(DynamicResourceRegistry, DynamicResourceTemplateRegistry)>,
}

fn attached<'a, T>(registry: &'a Option<T>, kind: &str) -> Result<&'a T, BuildError> {
    registry.as_ref().ok_or_else(|| {
        bad(format!(
            "this server started without {kind}, so it does not advertise them and none can be \
             added while it runs; register one before it starts"
        ))
    })
}

fn spec<T: serde::de::DeserializeOwned>(what: &str, args: Value) -> Result<T, BuildError> {
    serde_json::from_value(args).map_err(|e| bad(format!("{what}: {e}")))
}

fn key<'a>(what: &str, args: &'a Value) -> Result<&'a str, BuildError> {
    args.as_str()
        .ok_or_else(|| bad(format!("{what}: expected a string")))
}

impl Dynamic {
    /// Attach the registries for `kinds` (`"tools"`, `"resources"`,
    /// `"prompts"`), or all of them for `None`.
    pub(crate) fn attach(
        mut router: McpRouter,
        host: HostRef,
        kinds: Option<&[String]>,
    ) -> (McpRouter, Self) {
        let wants = |kind: &str| kinds.is_none_or(|kinds| kinds.iter().any(|k| k == kind));
        let (mut tools, mut prompts, mut resources) = (None, None, None);
        if wants("tools") {
            let (with, registry) = router.with_dynamic_tools();
            router = with;
            tools = Some(registry);
        }
        if wants("prompts") {
            let (with, registry) = router.with_dynamic_prompts();
            router = with;
            prompts = Some(registry);
        }
        if wants("resources") {
            let (with, fixed) = router.with_dynamic_resources();
            let (with, templates) = with.with_dynamic_resource_templates();
            router = with;
            resources = Some((fixed, templates));
        }
        (
            router,
            Self {
                host,
                tools,
                prompts,
                resources,
            },
        )
    }

    /// Run one registry operation.
    ///
    /// `add_tool`, `add_prompt`, `add_resource` and `add_template` take the
    /// same spec object as the server spec (the handler number must already be
    /// known to the host) and replace an entry of the same name. `remove_tool`
    /// and `remove_prompt` take a name, `remove_resource` a URI and
    /// `remove_template` a URI template; they return whether it existed.
    pub fn apply(&self, op: &str, args: Value) -> Result<Value, BuildError> {
        let tools = || attached(&self.tools, "tools");
        let prompts = || attached(&self.prompts, "prompts");
        let resources = || attached(&self.resources, "resources");
        Ok(match op {
            "add_tool" => {
                tools()?.register(build_tool(&spec(op, args)?, &self.host)?);
                Value::Null
            }
            "remove_tool" => json!(tools()?.unregister(key(op, &args)?)),
            "add_prompt" => {
                prompts()?.register(build_prompt(&spec(op, args)?, &self.host)?);
                Value::Null
            }
            "remove_prompt" => json!(prompts()?.unregister(key(op, &args)?)),
            "add_resource" => {
                resources()?
                    .0
                    .register(build_resource(&spec(op, args)?, &self.host)?);
                Value::Null
            }
            "remove_resource" => json!(resources()?.0.unregister(key(op, &args)?)),
            "add_template" => {
                resources()?
                    .1
                    .register(build_template(&spec(op, args)?, &self.host)?);
                Value::Null
            }
            "remove_template" => json!(resources()?.1.unregister(key(op, &args)?)),
            other => return Err(bad(format!("unknown registry operation {other}"))),
        })
    }
}

#[allow(dead_code)]
fn _assert_send_sync() {
    fn check<T: Send + Sync>() {}
    check::<Arc<Dynamic>>();
}
