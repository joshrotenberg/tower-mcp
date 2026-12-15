#![cfg(feature = "macros")]

use schemars::JsonSchema;
use serde::Deserialize;
use tower_mcp::CallToolResult;
use tower_mcp::tool_fn;

#[derive(Debug, Deserialize, JsonSchema)]
struct AddInput {
    a: i64,
    b: i64,
}

#[tool_fn(description = "Add two numbers")]
async fn add(input: AddInput) -> Result<CallToolResult, tower_mcp::Error> {
    Ok(CallToolResult::text(format!("{}", input.a + input.b)))
}

#[tool_fn(name = "custom-name", description = "Custom named tool")]
async fn multiply(input: AddInput) -> Result<CallToolResult, tower_mcp::Error> {
    Ok(CallToolResult::text(format!("{}", input.a * input.b)))
}

#[tokio::test]
async fn test_tool_fn_macro_generates_working_tool() {
    let tool = add_tool();
    assert_eq!(tool.name, "add");
    assert_eq!(tool.description.as_deref(), Some("Add two numbers"));

    let result = tool.call(serde_json::json!({"a": 2, "b": 3})).await;
    assert!(!result.is_error);
    assert_eq!(result.first_text().unwrap(), "5");
}

#[tokio::test]
async fn test_tool_fn_macro_custom_name() {
    let tool = multiply_tool();
    assert_eq!(tool.name, "custom-name");
    assert_eq!(tool.description.as_deref(), Some("Custom named tool"));

    let result = tool.call(serde_json::json!({"a": 4, "b": 5})).await;
    assert!(!result.is_error);
    assert_eq!(result.first_text().unwrap(), "20");
}

#[test]
fn test_tool_fn_macro_tool_registers_in_router() {
    use tower_mcp::McpRouter;

    // This verifies the macro output is compatible with McpRouter::tool()
    let _router = McpRouter::new()
        .server_info("test", "1.0.0")
        .tool(add_tool())
        .tool(multiply_tool());
}

#[tokio::test]
async fn test_tool_fn_default_name_converts_underscores_to_hyphens() {
    // Function name `add` has no underscores, so name stays "add"
    let tool = add_tool();
    assert_eq!(tool.name, "add");
}

// ---------------------------------------------------------------------------
// prompt_fn tests
// ---------------------------------------------------------------------------

use std::collections::HashMap;
use tower_mcp::prompt_fn;
use tower_mcp::protocol::GetPromptResult;

#[prompt_fn(description = "Greet someone", args(name = "Name to greet"))]
async fn greet(args: HashMap<String, String>) -> Result<GetPromptResult, tower_mcp::Error> {
    let name = args.get("name").cloned().unwrap_or_default();
    Ok(GetPromptResult::user_message(format!("Hello, {name}!")))
}

#[prompt_fn(
    name = "custom-prompt",
    description = "A custom named prompt",
    args(topic = "The topic", ?style = "Optional style")
)]
async fn summarize(args: HashMap<String, String>) -> Result<GetPromptResult, tower_mcp::Error> {
    let topic = args.get("topic").cloned().unwrap_or_default();
    let style = args.get("style").cloned().unwrap_or_else(|| "brief".into());
    Ok(GetPromptResult::user_message(format!(
        "Summarize {topic} in a {style} style"
    )))
}

#[tokio::test]
async fn test_prompt_fn_macro_generates_working_prompt() {
    let prompt = greet_prompt();
    assert_eq!(prompt.name, "greet");
    assert_eq!(prompt.description.as_deref(), Some("Greet someone"));
    assert_eq!(prompt.arguments.len(), 1);
    assert_eq!(prompt.arguments[0].name, "name");
    assert!(prompt.arguments[0].required);
}

#[tokio::test]
async fn test_prompt_fn_macro_custom_name_and_optional_args() {
    let prompt = summarize_prompt();
    assert_eq!(prompt.name, "custom-prompt");
    assert_eq!(prompt.arguments.len(), 2);

    // First arg is required
    assert_eq!(prompt.arguments[0].name, "topic");
    assert!(prompt.arguments[0].required);

    // Second arg is optional
    assert_eq!(prompt.arguments[1].name, "style");
    assert!(!prompt.arguments[1].required);
}

#[test]
fn test_prompt_fn_macro_registers_in_router() {
    use tower_mcp::McpRouter;

    let _router = McpRouter::new()
        .server_info("test", "1.0.0")
        .prompt(greet_prompt())
        .prompt(summarize_prompt());
}

// ---------------------------------------------------------------------------
// resource_fn tests
// ---------------------------------------------------------------------------

use tower_mcp::protocol::ReadResourceResult;
use tower_mcp::resource_fn;
use tower_mcp::resource_template_fn;

#[resource_fn(uri = "app://config", name = "config", description = "App config")]
async fn config() -> Result<ReadResourceResult, tower_mcp::Error> {
    Ok(ReadResourceResult::text("app://config", "debug=true"))
}

#[resource_fn(uri = "app://version", mime_type = "text/plain")]
async fn version() -> Result<ReadResourceResult, tower_mcp::Error> {
    Ok(ReadResourceResult::text("app://version", "1.0.0"))
}

#[test]
fn test_resource_fn_macro_generates_resource() {
    let resource = config_resource();
    assert_eq!(resource.uri, "app://config");
    assert_eq!(resource.name, "config");
    assert_eq!(resource.description.as_deref(), Some("App config"));
}

#[test]
fn test_resource_fn_macro_default_name() {
    let resource = version_resource();
    assert_eq!(resource.uri, "app://version");
    assert_eq!(resource.name, "version");
}

#[test]
fn test_resource_fn_macro_registers_in_router() {
    use tower_mcp::McpRouter;

    let _router = McpRouter::new()
        .server_info("test", "1.0.0")
        .resource(config_resource())
        .resource(version_resource());
}

// ---------------------------------------------------------------------------
// resource_template_fn tests
// ---------------------------------------------------------------------------

#[resource_template_fn(
    uri_template = "file:///{+path}",
    name = "file",
    description = "Read a file"
)]
async fn read_file(
    uri: String,
    vars: HashMap<String, String>,
) -> Result<ReadResourceResult, tower_mcp::Error> {
    let path = vars.get("path").cloned().unwrap_or_default();
    Ok(ReadResourceResult::text(uri, format!("contents of {path}")))
}

#[resource_template_fn(uri_template = "db://users/{id}")]
async fn get_user(
    uri: String,
    _vars: HashMap<String, String>,
) -> Result<ReadResourceResult, tower_mcp::Error> {
    Ok(ReadResourceResult::text(uri, "user data"))
}

#[test]
fn test_resource_template_fn_macro_generates_template() {
    let template = read_file_resource_template();
    assert_eq!(template.uri_template, "file:///{+path}");
    assert_eq!(template.name, "file");
    assert_eq!(template.description.as_deref(), Some("Read a file"));
}

#[test]
fn test_resource_template_fn_macro_default_name() {
    let template = get_user_resource_template();
    assert_eq!(template.uri_template, "db://users/{id}");
    // Default name comes from the template builder (uri_template itself)
}

#[test]
fn test_resource_template_fn_macro_registers_in_router() {
    use tower_mcp::McpRouter;

    let _router = McpRouter::new()
        .server_info("test", "1.0.0")
        .resource_template(read_file_resource_template())
        .resource_template(get_user_resource_template());
}

// ---------------------------------------------------------------------------
// raw identifier handlers (#1762)
// ---------------------------------------------------------------------------

#[tool_fn(description = "Tool whose handler is a raw identifier")]
async fn r#type(input: AddInput) -> Result<CallToolResult, tower_mcp::Error> {
    Ok(CallToolResult::text(format!("{}", input.a - input.b)))
}

#[tool_fn(description = "Raw identifier with underscores")]
async fn r#move_item(input: AddInput) -> Result<CallToolResult, tower_mcp::Error> {
    Ok(CallToolResult::text(format!("{}", input.a + input.b)))
}

#[tool_fn(name = "explicit-name", description = "Explicit name on a raw handler")]
async fn r#struct(input: AddInput) -> Result<CallToolResult, tower_mcp::Error> {
    Ok(CallToolResult::text(format!("{}", input.a * input.b)))
}

#[prompt_fn(
    description = "Prompt whose handler is a raw identifier",
    args(topic = "Topic")
)]
async fn r#match(args: HashMap<String, String>) -> Result<GetPromptResult, tower_mcp::Error> {
    let topic = args.get("topic").cloned().unwrap_or_default();
    Ok(GetPromptResult::user_message(format!("match {topic}")))
}

#[resource_fn(
    uri = "app://static",
    description = "Resource whose handler is a raw identifier"
)]
async fn r#static() -> Result<ReadResourceResult, tower_mcp::Error> {
    Ok(ReadResourceResult::text("app://static", "static contents"))
}

#[resource_template_fn(uri_template = "loop://{id}")]
async fn r#loop(
    uri: String,
    vars: HashMap<String, String>,
) -> Result<ReadResourceResult, tower_mcp::Error> {
    let id = vars.get("id").cloned().unwrap_or_default();
    Ok(ReadResourceResult::text(uri, format!("loop {id}")))
}

#[tokio::test]
async fn test_tool_fn_raw_identifier_default_name() {
    let tool = type_tool();
    assert_eq!(tool.name, "type");

    let result = tool.call(serde_json::json!({"a": 7, "b": 3})).await;
    assert!(!result.is_error);
    assert_eq!(result.first_text().unwrap(), "4");
}

#[tokio::test]
async fn test_tool_fn_raw_identifier_converts_underscores_to_hyphens() {
    let tool = move_item_tool();
    assert_eq!(tool.name, "move-item");

    let result = tool.call(serde_json::json!({"a": 1, "b": 2})).await;
    assert!(!result.is_error);
    assert_eq!(result.first_text().unwrap(), "3");
}

#[tokio::test]
async fn test_tool_fn_raw_identifier_explicit_name_wins() {
    let tool = struct_tool();
    assert_eq!(tool.name, "explicit-name");

    let result = tool.call(serde_json::json!({"a": 6, "b": 7})).await;
    assert!(!result.is_error);
    assert_eq!(result.first_text().unwrap(), "42");
}

#[tokio::test]
async fn test_prompt_fn_raw_identifier_default_name() {
    let prompt = match_prompt();
    assert_eq!(prompt.name, "match");

    let mut args = HashMap::new();
    args.insert("topic".to_string(), "rust".to_string());
    let result = prompt.get(args).await.unwrap();
    assert_eq!(result.messages.len(), 1);
    assert_eq!(result.messages[0].content.as_text(), Some("match rust"));
}

#[tokio::test]
async fn test_resource_fn_raw_identifier_default_name() {
    let resource = static_resource();
    assert_eq!(resource.uri, "app://static");
    assert_eq!(resource.name, "static");

    let result = resource.read().await;
    assert_eq!(result.first_text(), Some("static contents"));
}

#[tokio::test]
async fn test_resource_template_fn_raw_identifier_constructor() {
    // resource_template_fn derives no default name; the builder falls back to
    // the URI template, so only the constructor name depends on the handler.
    let template = loop_resource_template();
    assert_eq!(template.uri_template, "loop://{id}");
    assert_eq!(template.name, "loop://{id}");

    let vars = template.match_uri("loop://42").unwrap();
    let result = template.read("loop://42", vars).await.unwrap();
    assert_eq!(result.first_text(), Some("loop 42"));
}

#[test]
fn test_raw_identifier_handlers_register_in_router() {
    use tower_mcp::McpRouter;

    let _router = McpRouter::new()
        .server_info("test", "1.0.0")
        .tool(type_tool())
        .tool(move_item_tool())
        .tool(struct_tool())
        .prompt(match_prompt())
        .resource(static_resource())
        .resource_template(loop_resource_template());
}

// ---------------------------------------------------------------------------
// raw identifier prompt arguments (#1765)
// ---------------------------------------------------------------------------

#[prompt_fn(
    description = "Prompt whose arguments are raw identifiers",
    args(r#type = "Kind of thing", ?r#ref = "Where it is defined")
)]
async fn describe(args: HashMap<String, String>) -> Result<GetPromptResult, tower_mcp::Error> {
    Ok(GetPromptResult::user_message(format!(
        "type={:?} ref={:?}",
        args.get("type"),
        args.get("ref")
    )))
}

#[prompt_fn(
    description = "Prompt whose arguments are bare keywords",
    args(type = "Kind of thing", ?match = "Pattern to match")
)]
async fn find(args: HashMap<String, String>) -> Result<GetPromptResult, tower_mcp::Error> {
    Ok(GetPromptResult::user_message(format!(
        "type={:?} match={:?}",
        args.get("type"),
        args.get("match")
    )))
}

#[test]
fn test_prompt_fn_raw_identifier_arguments_are_listed_without_prefix() {
    let definition = describe_prompt().definition();
    assert_eq!(definition.arguments.len(), 2);

    assert_eq!(definition.arguments[0].name, "type");
    assert_eq!(
        definition.arguments[0].description.as_deref(),
        Some("Kind of thing")
    );
    assert!(definition.arguments[0].required);

    assert_eq!(definition.arguments[1].name, "ref");
    assert_eq!(
        definition.arguments[1].description.as_deref(),
        Some("Where it is defined")
    );
    assert!(!definition.arguments[1].required);
}

// Goes through the router, which rejects a request that omits a required
// argument under its declared name.
#[cfg(feature = "testing")]
#[tokio::test]
async fn test_prompt_fn_raw_identifier_arguments_reach_handler() {
    use tower_mcp::{McpRouter, TestClient};

    let router = McpRouter::new()
        .server_info("test", "1.0.0")
        .prompt(describe_prompt());
    let mut client = TestClient::from_router(router);
    client.initialize().await;

    let prompts = client.list_prompts().await;
    assert_eq!(prompts[0]["arguments"][0]["name"], "type");
    assert_eq!(prompts[0]["arguments"][1]["name"], "ref");

    let mut args = HashMap::new();
    args.insert("type".to_string(), "struct".to_string());
    let result = client.get_prompt("describe", args.clone()).await;
    assert_eq!(
        result.messages[0].content.as_text(),
        Some(r#"type=Some("struct") ref=None"#)
    );

    args.insert("ref".to_string(), "lib.rs".to_string());
    let result = client.get_prompt("describe", args).await;
    assert_eq!(
        result.messages[0].content.as_text(),
        Some(r#"type=Some("struct") ref=Some("lib.rs")"#)
    );

    let error = client
        .send_request_expect_error(
            "prompts/get",
            Some(serde_json::json!({"name": "describe", "arguments": {}})),
        )
        .await;
    assert_eq!(error["code"], -32602);
    assert_eq!(
        error["data"]["missingArguments"],
        serde_json::json!(["type"])
    );
}

#[tokio::test]
async fn test_prompt_fn_bare_keyword_arguments() {
    let prompt = find_prompt();
    assert_eq!(prompt.arguments.len(), 2);
    assert_eq!(prompt.arguments[0].name, "type");
    assert!(prompt.arguments[0].required);
    assert_eq!(prompt.arguments[1].name, "match");
    assert!(!prompt.arguments[1].required);

    let mut args = HashMap::new();
    args.insert("type".to_string(), "struct".to_string());
    args.insert("match".to_string(), "Foo*".to_string());
    let result = prompt.get(args).await.unwrap();
    assert_eq!(
        result.messages[0].content.as_text(),
        Some(r#"type=Some("struct") match=Some("Foo*")"#)
    );
}
