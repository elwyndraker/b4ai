//! `b4ai agent "task"`: Claude drives the browser from the terminal. The
//! loop runs here, on the user's computer, with the same tools, policy and
//! approvals as the MCP server.

use std::collections::BTreeMap;
use std::sync::Arc;

use anthropic::error::RequestError;
use anthropic::types::beta::messages::{
    BetaBase64ImageSourceMediaType, BetaCacheControl, BetaContentBlock, BetaContentBlockParam, BetaEffortLevel,
    BetaFallbacksParam, BetaImageBlockParam, BetaMessageParam, BetaOutputConfig, BetaStopReason, BetaTextBlockParam,
    BetaTool, BetaToolInputSchema, BetaToolResultBlockParam, BetaToolResultBlockParamContentItem, BetaToolUseBlock,
    MessageCreateParams,
};
use anthropic::{CallError, Client};
use anyhow::{Context, Result, bail};
use b4ai_guard::TerminalApprover;
use serde_json::Value;

use crate::BrowserArgs;
use crate::mcp::{self, Server};

pub const DEFAULT_MODEL: &str = "claude-opus-5-6";
const MAX_TOKENS: i64 = 16_000;
const PROMPT: &str = "You carry out one task for the user in this browser, then stop. Nobody can answer questions \
while you work, so make sensible choices and say what you assumed. Prefer the cheapest view that shows what you \
need. Finish with the answer itself in plain text: short, with the facts the user asked for and where they came \
from. If you could not do all of it, say exactly what is missing.";

pub async fn run(args: BrowserArgs, task: String, model: String, max_turns: usize, save: Option<String>) -> Result<()> {
    let client = Client::from_env().map_err(|e| anyhow::anyhow!(e)).context(SETUP)?;
    let mut server = Server::with_approver(args, Arc::new(mcp::Client::http()), Arc::new(TerminalApprover));
    let result = drive(&client, &mut server, &task, &model, max_turns).await;
    let saved = match (&result, save) {
        (Ok(_), Some(name)) => Some(crate::script::save_named(&name, server.steps())),
        _ => None,
    };
    server.close().await;
    say!("{}", result?);
    if let Some(saved) = saved {
        eprintln!("{}", saved?);
    }
    Ok(())
}

const SETUP: &str = "the built-in agent needs access to the Claude API: run `ant auth login`, or set \
ANTHROPIC_API_KEY. (Inside Claude Code, Cursor and other AI apps you don't need this: use `b4ai setup`)";

fn tools(with_wallet: bool) -> Result<Vec<BetaTool>> {
    let all = mcp::tools();
    all.as_array()
        .into_iter()
        .flatten()
        .filter(|t| with_wallet || !t["name"].as_str().unwrap_or_default().starts_with("wallet_"))
        .map(|t| {
            let schema = BetaToolInputSchema::try_from(t["inputSchema"].clone())?;
            Ok(BetaTool::new(t["name"].as_str().context("tool without a name")?, schema)
                .description(t["description"].as_str().unwrap_or_default().to_string()))
        })
        .collect()
}

async fn drive(client: &Client, server: &mut Server, task: &str, model: &str, max_turns: usize) -> Result<String> {
    let system = format!("{}\n\n{PROMPT}", mcp::INSTRUCTIONS);
    // Only ever added to, so every request reuses the cached start.
    let mut params = MessageCreateParams::new(model, [BetaMessageParam::user(task)], MAX_TOKENS)
        .system(system)
        .output_config(BetaOutputConfig::new().effort(BetaEffortLevel::Medium))
        .cache_control(BetaCacheControl::ephemeral())
        // If a safety check wrongly stops the model, another one takes over.
        .add_beta("server-side-fallback-2026-07-01")
        .fallbacks(BetaFallbacksParam::Default);
    for tool in tools(server.wallet()?.is_some())? {
        params = params.add_tool(tool);
    }
    let (mut read, mut cached, mut written) = (0, 0, 0);
    for _ in 0..max_turns {
        let mut reply = match client.beta().messages().create(&params).await {
            Ok(r) => r,
            Err(CallError::Request(RequestError::MissingCredentials { .. })) => bail!(SETUP),
            Err(e) => return Err(anyhow::anyhow!(e)).context("asking the model"),
        };
        read += reply.usage.input_tokens + reply.usage.cache_creation_input_tokens.unwrap_or(0);
        cached += reply.usage.cache_read_input_tokens.unwrap_or(0);
        written += reply.usage.output_tokens;
        tidy(&mut reply.content);
        match &reply.stop_reason {
            Some(BetaStopReason::ToolUse) => {}
            Some(BetaStopReason::EndTurn) => {
                eprintln!("tokens: {read} read, {cached} read from cache, {written} written");
                return Ok(reply.text());
            }
            Some(BetaStopReason::PauseTurn) => {
                params = params.add_message(reply);
                continue;
            }
            Some(BetaStopReason::Refusal) => bail!("the model declined this task"),
            Some(BetaStopReason::MaxTokens) => bail!("the model's reply was cut off before it finished"),
            other => bail!("the model stopped unexpectedly ({other:?})"),
        }
        let calls: Vec<BetaToolUseBlock> = reply.tool_uses().cloned().collect();
        params = params.add_message(reply);
        let mut results: Vec<BetaContentBlockParam> = Vec::with_capacity(calls.len());
        // One at a time: they all act on the same page.
        for call in &calls {
            results.push(use_tool(server, call).await.into());
        }
        params = params.add_message(BetaMessageParam::user(results));
    }
    bail!("stopped after {max_turns} replies without finishing (see --max-turns)")
}

/// What came before a hand-over to another model can't be sent back, and
/// neither can empty text.
fn tidy(content: &mut Vec<BetaContentBlock>) {
    let handover = content.iter().rposition(|b| b.kind() == "fallback").unwrap_or(0);
    let mut i = 0;
    content.retain(|b| {
        let before = i < handover;
        i += 1;
        match b {
            BetaContentBlock::Text(t) => !t.text.is_empty(),
            BetaContentBlock::ToolUse(_) | BetaContentBlock::Thinking(_) | BetaContentBlock::RedactedThinking(_) => {
                !before
            }
            _ => true,
        }
    });
}

async fn use_tool(server: &mut Server, call: &BetaToolUseBlock) -> BetaToolResultBlockParam {
    let input = match call.parse_input::<BTreeMap<String, Value>>() {
        Ok(map) => Value::Object(map.into_iter().collect()),
        Err(e) => return call.error_result(format!("invalid input: {e}")),
    };
    // Never what is typed: it can be private.
    let detail = ["url", "id", "key", "mode", "direction", "name"].iter().find_map(|k| input.get(*k));
    eprintln!("· {}{}", call.name.replace("browser_", ""), detail.map(|d| format!(" {d}")).unwrap_or_default());
    match server.run_tool(&call.name, &input).await {
        Ok(parts) => {
            let blocks: Vec<BetaToolResultBlockParamContentItem> = parts
                .iter()
                .map(|p| match p["data"].as_str() {
                    Some(data) => BetaImageBlockParam::from_base64(data, BetaBase64ImageSourceMediaType::Jpeg).into(),
                    None => BetaTextBlockParam::new(p["text"].as_str().unwrap_or_default()).into(),
                })
                .collect();
            call.result(blocks)
        }
        Err(e) => call.error_result(format!("error: {e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anthropic::transport::mock::MockHttpClient;
    use serde_json::json;

    fn reply(content: Value, stop: &str) -> String {
        json!({ "id": "msg_1", "type": "message", "role": "assistant", "model": DEFAULT_MODEL, "content": content,
                "stop_reason": stop, "stop_sequence": null, "usage": { "input_tokens": 10, "output_tokens": 5 } })
        .to_string()
    }

    /// The whole loop against a real browser and a scripted model.
    #[tokio::test(flavor = "multi_thread")]
    async fn drives_the_browser_and_answers() {
        let Some(args) = crate::test_args() else { return };
        let api = MockHttpClient::new();
        let open = json!([{ "type": "thinking", "thinking": "", "signature": "sig" },
            { "type": "tool_use", "id": "t1", "name": "browser_navigate",
              "input": { "url": "data:text/html,<title>Shop</title><p>Tea costs 4 euro</p><button>Buy now</button>" } }]);
        let buy = json!([{ "type": "tool_use", "id": "t2", "name": "browser_click", "input": { "id": 1 } },
            { "type": "tool_use", "id": "t3", "name": "nonsense", "input": {} }]);
        api.push_json(200, reply(open, "tool_use"));
        api.push_json(200, reply(buy, "tool_use"));
        api.push_json(200, reply(json!([{ "type": "text", "text": "4 euro" }]), "end_turn"));

        let client = Arc::new(mcp::Client::http());
        let mut server = Server::with_approver(args, client, crate::no_human());
        let answer = drive(&api.client(), &mut server, "What does tea cost?", DEFAULT_MODEL, 5).await.unwrap();
        assert_eq!(answer, "4 euro");
        assert_eq!(server.steps().len(), 1, "only the step that worked");
        server.close().await;

        let sent: Vec<Value> = api.requests().iter().map(|r| r.json()).collect();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0]["cache_control"]["type"], "ephemeral");
        assert!(!sent[0]["tools"].to_string().contains("wallet_"));
        let last = sent[2]["messages"].as_array().unwrap();
        // Earlier messages are never changed, or the cache (and thinking) would be lost.
        assert_eq!(last[..3], sent[1]["messages"].as_array().unwrap()[..]);
        assert_eq!(last[1]["content"][0]["signature"], "sig");
        assert!(last[2].to_string().contains("Tea costs 4 euro"));
        // Buying needs a person, whatever the model wants; every call gets a result.
        let results = last[4]["content"].as_array().unwrap();
        assert!(results[0]["is_error"] == true && results[0].to_string().contains("approval"), "{results:?}");
        assert!(results[1]["is_error"] == true && results[1]["tool_use_id"] == "t3");
    }

    #[test]
    fn a_refused_attempt_is_not_sent_back() {
        let mut content: Vec<BetaContentBlock> = serde_json::from_value(json!([
            { "type": "tool_use", "id": "old", "name": "x", "input": {} },
            { "type": "fallback", "from": { "model": "a" }, "to": { "model": "b" }, "trigger": { "type": "refusal", "category": null } },
            { "type": "text", "text": "" },
            { "type": "tool_use", "id": "new", "name": "x", "input": {} }
        ]))
        .unwrap();
        tidy(&mut content);
        let kinds: Vec<_> = content.iter().map(|b| b.kind().to_string()).collect();
        assert_eq!(kinds, ["fallback", "tool_use"]);
    }
}
