//! Notifications that no request caused.
//!
//! A handler notifies through its request context. Code outside a request (a
//! file watcher, a timer) uses a [`Notifier`]: the HTTP transport fans what it
//! sends out to every session and every `subscriptions/listen` stream.

use std::sync::{Arc, OnceLock};

use serde_json::{Value, json};
use tower_mcp::context::{
    NotificationReceiver, NotificationSender, ServerNotification, notification_channel,
};
use tower_mcp::protocol::{LogLevel, LoggingMessageParams};

use crate::Failure;

/// Sends server notifications from outside a request. Cheap to clone.
#[derive(Clone, Default)]
pub struct Notifier {
    tx: Arc<OnceLock<NotificationSender>>,
}

impl Notifier {
    /// Called by the transport once: the receiving end of this notifier.
    pub(crate) fn connect(&self) -> NotificationReceiver {
        let (tx, rx) = notification_channel(256);
        let _ = self.tx.set(tx);
        rx
    }

    /// Send one notification by name. Returns `false` when nothing is
    /// listening (the transport is stdio, is not up yet, or its buffer is full).
    ///
    /// `op` is `tools_list_changed`, `prompts_list_changed`,
    /// `resources_list_changed`, `resource_updated` (`args` is the URI) or
    /// `log` (`args` is `{level, data, logger?}`).
    pub fn notify(&self, op: &str, args: &Value) -> Result<Value, Failure> {
        let notification = match op {
            "tools_list_changed" => ServerNotification::ToolsListChanged,
            "prompts_list_changed" => ServerNotification::PromptsListChanged,
            "resources_list_changed" => ServerNotification::ResourcesListChanged,
            "resource_updated" => ServerNotification::ResourceUpdated {
                uri: args.as_str().unwrap_or_default().to_string(),
            },
            "log" => {
                let level: LogLevel =
                    serde_json::from_value(args["level"].clone()).map_err(|e| Failure::Rpc {
                        code: -32602,
                        message: format!("log level: {e}"),
                        data: None,
                    })?;
                let mut params = LoggingMessageParams::new(level, args["data"].clone());
                if let Some(logger) = args["logger"].as_str() {
                    params.logger = Some(logger.to_string());
                }
                ServerNotification::LogMessage(params)
            }
            other => return Err(Failure::Raised(format!("unknown notification {other}"))),
        };
        Ok(json!(
            self.tx
                .get()
                .is_some_and(|tx| tx.try_send(notification).is_ok())
        ))
    }
}
