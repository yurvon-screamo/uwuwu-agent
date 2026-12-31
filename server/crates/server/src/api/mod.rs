//! HTTP/MCP-presentation: health/статус, JSON-RPC streamable HTTP, инструменты.

pub(crate) mod attachment_ids;
mod docs_export;
mod http;
pub(crate) mod login;
#[cfg(test)]
mod login_tests;
mod mcp;
pub(crate) mod oauth;
pub(crate) mod public_docs;
pub(crate) mod public_docs_assets;
pub(crate) mod public_docs_split;
mod public_queue;
#[cfg(test)]
#[path = "public_queue_tests.rs"]
mod public_queue_tests;
mod text_input;
mod tools;
pub mod ui;
pub(crate) mod ui_attachments;
pub(crate) mod ui_card;
pub(crate) mod ui_comment;
pub(crate) mod ui_crons;
pub(crate) mod ui_dates;
pub(crate) mod ui_devices;
pub(crate) mod ui_devices_edit;
pub(crate) mod ui_goals;
pub(crate) mod ui_projects;
pub(crate) mod ui_repair;
pub(crate) mod ui_secrets;
pub(crate) mod ui_spawn_settings;
pub(crate) mod ui_wiki;
pub(crate) mod ui_wiki_fm;
pub(crate) mod ui_wiki_save;
#[cfg(test)]
pub(crate) mod ui_wiki_testwiki_tests;
pub(crate) mod ui_wiki_write;
pub(crate) mod ui_write;
mod verbatim_gate;
pub(crate) mod web_ui;

#[cfg(test)]
mod attachment_tools_tests;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod collision_tests;

#[cfg(test)]
mod mcp_factory_tests;

#[cfg(test)]
mod mcp_factory_role_tests;

#[cfg(test)]
mod questions_tests;

#[cfg(test)]
mod secrets_file_mode_get_tests;

#[cfg(test)]
mod secrets_file_mode_tests;

#[cfg(test)]
mod secrets_file_mode_transient_tests;
mod session_compact;
#[cfg(test)]
mod session_compact_live_tests;
#[cfg(test)]
mod session_compact_tests;

#[cfg(test)]
mod secrets_tests;

#[cfg(test)]
mod ui_secrets_delete_tests;

#[cfg(test)]
mod ui_secrets_tests;

#[cfg(test)]
mod tools_pins_tests;

#[cfg(test)]
mod tools_direct_contract_tests;

#[cfg(test)]
mod tools_tests;

#[cfg(test)]
mod owner_answer_relay_tests;

#[cfg(test)]
mod docs_blob_pins_tests;

#[cfg(test)]
mod verbatim_gate_tests;

#[cfg(test)]
mod verbatim_export_tests;

#[cfg(test)]
mod first_edit_pins_tests;

#[cfg(test)]
mod pr_status_tester_tests;

#[cfg(test)]
mod pr_status_head_tester_tests;

pub use http::{router as http_router, AppState};
pub use mcp::{router as mcp_router, McpState};
pub use oauth::{build_oauth, OauthGate, OauthVerdict};
/// Поверхность тулов для watermark (#2658): исполнитель считает
/// surface_hash по тому же реестру, что отдаёт tools/list.
pub(crate) use tools::tool_descriptors;
pub use tools::ToolHub;
