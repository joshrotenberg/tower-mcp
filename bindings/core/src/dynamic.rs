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
    tools: DynamicToolRegistry,
    prompts: DynamicPromptRegistry,
    resources: DynamicResourceRegistry,
    templates: DynamicResourceTemplateRegistry,
}

fn spec<T: serde::de::DeserializeOwned>(what: &str, args: Value) -> Result<T, BuildError> {
    serde_json::from_value(args).map_err(|e| bad(format!("{what}: {e}")))
}

fn key<'a>(what: &str, args: &'a Value) -> Result<&'a str, BuildError> {
    args.as_str()
        .ok_or_else(|| bad(format!("{what}: expected a string")))
}

impl Dynamic {
    pub(crate) fn attach(router: McpRouter, host: HostRef) -> (McpRouter, Self) {
        let (router, tools) = router.with_dynamic_tools();
        let (router, prompts) = router.with_dynamic_prompts();
        let (router, resources) = router.with_dynamic_resources();
        let (router, templates) = router.with_dynamic_resource_templates();
        (
            router,
            Self {
                host,
                tools,
                prompts,
                resources,
                templates,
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
        Ok(match op {
            "add_tool" => {
                self.tools
                    .register(build_tool(&spec(op, args)?, &self.host)?);
                Value::Null
            }
            "remove_tool" => json!(self.tools.unregister(key(op, &args)?)),
            "add_prompt" => {
                self.prompts
                    .register(build_prompt(&spec(op, args)?, &self.host)?);
                Value::Null
            }
            "remove_prompt" => json!(self.prompts.unregister(key(op, &args)?)),
            "add_resource" => {
                self.resources
                    .register(build_resource(&spec(op, args)?, &self.host)?);
                Value::Null
            }
            "remove_resource" => json!(self.resources.unregister(key(op, &args)?)),
            "add_template" => {
                self.templates
                    .register(build_template(&spec(op, args)?, &self.host)?);
                Value::Null
            }
            "remove_template" => json!(self.templates.unregister(key(op, &args)?)),
            other => return Err(bad(format!("unknown registry operation {other}"))),
        })
    }
}

#[allow(dead_code)]
fn _assert_send_sync() {
    fn check<T: Send + Sync>() {}
    check::<Arc<Dynamic>>();
}
