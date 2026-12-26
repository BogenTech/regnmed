//! The Streamable HTTP transport (docs/agent.md «Koble til agenten din»):
//! what one POST to `/mcp` means and answers. No sockets and no tokens here;
//! `regnmed-api` owns both.
//!
//! Stateless in both protocol eras. 2026-07-28 carries its version and
//! capabilities in every request. The older revisions open with
//! `initialize`, which here remembers nothing: no session id is issued, and
//! every request stands on its own.

use serde_json::{Map, Value, json};

use crate::{HOSTED_INSTRUCTIONS, Server, server_info};

const MODERN: &str = "2026-07-28";
/// Newest first: the answer to an `initialize` for a revision we do not know.
const LEGACY: [&str; 2] = ["2025-11-25", "2025-06-18"];

const HEADER_MISMATCH: i32 = -32020;
const UNSUPPORTED_VERSION: i32 = -32022;
const INVALID_REQUEST: i32 = -32600;
const INVALID_PARAMS: i32 = -32602;

/// How long a client may keep the lists. The menu follows the person's
/// roles, so it is short.
const LIST_TTL_MS: u64 = 5 * 60 * 1000;

/// The protocol's own headers, as they arrived.
#[derive(Default, Clone, Copy)]
pub struct Headers<'a> {
    /// `MCP-Protocol-Version`
    pub version: Option<&'a str>,
    /// `Mcp-Method`
    pub method: Option<&'a str>,
    /// `Mcp-Name`
    pub name: Option<&'a str>,
}

/// The HTTP status, and the JSON body if there is one.
pub type Answer = (u16, Option<Value>);

fn refuse(status: u16, id: &Value, code: i32, message: &str, data: Option<Value>) -> Answer {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    (
        status,
        Some(json!({ "jsonrpc": "2.0", "id": id, "error": error })),
    )
}

/// `Mcp-Name` may travel as `=?base64?…?=` (a name outside ASCII).
fn header_value(raw: &str) -> Option<String> {
    let Some(encoded) = raw
        .strip_prefix("=?base64?")
        .and_then(|r| r.strip_suffix("?="))
    else {
        return Some(raw.to_string());
    };
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    String::from_utf8(bytes).ok()
}

impl Server {
    /// Answers one POST.
    pub async fn handle_http(&self, headers: Headers<'_>, body: &[u8]) -> Answer {
        let Ok(message) = serde_json::from_slice::<Value>(body) else {
            return refuse(400, &Value::Null, -32700, "the body is not JSON", None);
        };
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // Also a batch, which no revision we speak allows.
            return refuse(400, &id, INVALID_REQUEST, "one request at a time", None);
        };
        let params = message
            .get("params")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let meta = params.get("_meta").and_then(Value::as_object);
        let in_body = meta
            .and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"))
            .and_then(Value::as_str);

        let is_notification = message.get("id").is_none();
        // The older revisions name the version in the header alone, and the
        // first call (`initialize`) names it in neither place.
        let legacy = in_body.is_none() && headers.version.is_none_or(|v| LEGACY.contains(&v));
        if legacy {
            if is_notification {
                return (202, None);
            }
            return self.legacy(id, method, &params).await;
        }

        let version = match (headers.version, in_body) {
            (Some(header), Some(body)) if header == body => header,
            // A version we do not speak is answered as such even when the
            // body names none, so the client learns which ones we do.
            (Some(header), None) if header != MODERN => header,
            (Some(_), None) => {
                let why = "_meta lacks io.modelcontextprotocol/protocolVersion";
                return refuse(400, &id, INVALID_PARAMS, why, None);
            }
            _ => {
                let why = "MCP-Protocol-Version does not match the version in _meta";
                return refuse(400, &id, HEADER_MISMATCH, why, None);
            }
        };
        if version != MODERN {
            let supported: Vec<&str> = std::iter::once(MODERN).chain(LEGACY).collect();
            let data = json!({ "supported": supported, "requested": version });
            let why = "Unsupported protocol version";
            return refuse(400, &id, UNSUPPORTED_VERSION, why, Some(data));
        }
        if !meta
            .and_then(|m| m.get("io.modelcontextprotocol/clientCapabilities"))
            .is_some_and(Value::is_object)
        {
            let why = "_meta lacks io.modelcontextprotocol/clientCapabilities";
            return refuse(400, &id, INVALID_PARAMS, why, None);
        }
        if headers.method != Some(method) {
            let why = "Mcp-Method does not match the method in the body";
            return refuse(400, &id, HEADER_MISMATCH, why, None);
        }
        if matches!(method, "tools/call" | "prompts/get")
            && headers.name.and_then(header_value).as_deref()
                != params.get("name").and_then(Value::as_str)
        {
            let why = "Mcp-Name does not match the name in the body";
            return refuse(400, &id, HEADER_MISMATCH, why, None);
        }
        if is_notification {
            return (202, None);
        }

        let mut result = match method {
            "server/discover" => json!({
                "supportedVersions": std::iter::once(MODERN).chain(LEGACY).collect::<Vec<_>>(),
                "capabilities": { "tools": {}, "prompts": {} },
                "instructions": HOSTED_INSTRUCTIONS,
            }),
            _ => match self.answer(method, &params).await {
                Ok(result) => result,
                Err(error) => {
                    let status = if error.is_unknown_method() { 404 } else { 200 };
                    return refuse(status, &id, error.code(), &error.to_string(), None);
                }
            },
        };
        result["resultType"] = json!("complete");
        result["_meta"] = json!({ "io.modelcontextprotocol/serverInfo": server_info() });
        // Whose answer it is: the menu is the caller's own, the rest is not.
        let scope = match method {
            "tools/list" => Some("private"),
            "server/discover" | "prompts/list" => Some("public"),
            _ => None,
        };
        if let Some(scope) = scope {
            result["ttlMs"] = json!(LIST_TTL_MS);
            result["cacheScope"] = json!(scope);
        }
        (
            200,
            Some(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
        )
    }

    async fn legacy(&self, id: Value, method: &str, params: &Map<String, Value>) -> Answer {
        let result = match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(Value::as_str);
                let version = asked.filter(|v| LEGACY.contains(v)).unwrap_or(LEGACY[0]);
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {}, "prompts": {} },
                    "serverInfo": server_info(),
                    "instructions": HOSTED_INSTRUCTIONS,
                })
            }
            "ping" => json!({}),
            _ => match self.answer(method, params).await {
                Ok(result) => result,
                Err(error) => {
                    return refuse(200, &id, error.code(), &error.to_string(), None);
                }
            },
        };
        (
            200,
            Some(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Client;

    /// Nothing listens there: these tests are about the protocol.
    fn server() -> Server {
        Server::hosted(Client::new("http://127.0.0.1:1", None, "test"))
    }

    fn modern(method: &str, extra: Value) -> Vec<u8> {
        let mut params = extra;
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": MODERN,
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params})
            .to_string()
            .into_bytes()
    }

    fn headers<'a>(method: &'a str, name: Option<&'a str>) -> Headers<'a> {
        Headers {
            version: Some(MODERN),
            method: Some(method),
            name,
        }
    }

    fn code(answer: &Answer) -> (u16, i64) {
        let body = answer.1.as_ref().expect("a body");
        (answer.0, body["error"]["code"].as_i64().unwrap_or(0))
    }

    #[tokio::test]
    async fn discover_says_which_versions_and_carries_the_required_fields() {
        let (status, body) = server()
            .handle_http(
                headers("server/discover", None),
                &modern("server/discover", json!({})),
            )
            .await;
        let result = &body.unwrap()["result"];
        assert_eq!(status, 200);
        assert_eq!(result["resultType"], "complete");
        assert_eq!(result["supportedVersions"][0], MODERN);
        assert_eq!(result["cacheScope"], "public");
        assert!(result["ttlMs"].is_u64());
        assert_eq!(
            result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
            "regnmed"
        );
        // A client may show the model only the start of this.
        let start: String = HOSTED_INSTRUCTIONS.chars().take(512).collect();
        assert!(start.contains("`selskaper`"));
    }

    #[tokio::test]
    async fn a_modern_request_that_contradicts_itself_is_refused() {
        let s = server();
        let list = modern("tools/list", json!({}));
        let call = modern("prompts/get", json!({"name": "bokforer"}));
        let old = Headers {
            version: Some("2025-11-25"),
            ..headers("tools/list", None)
        };
        for (h, body, why) in [
            (headers("tools/call", None), &list, "another method"),
            (headers("prompts/get", None), &call, "no name"),
            (headers("prompts/get", Some("x")), &call, "another name"),
            (old, &list, "another version"),
            (Headers::default(), &list, "no headers"),
        ] {
            assert_eq!(code(&s.handle_http(h, body).await), (400, -32020), "{why}");
        }
        let encoded = "=?base64?Ym9rZm9yZXI=?=";
        let (status, _) = s
            .handle_http(headers("prompts/get", Some(encoded)), &call)
            .await;
        assert_eq!(status, 200, "a base64 name is read before it is compared");

        // Without what every request must carry.
        let bare = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#;
        let no_capabilities = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":
            {"_meta":{"io.modelcontextprotocol/protocolVersion": MODERN}}})
        .to_string();
        for body in [&bare[..], no_capabilities.as_bytes()] {
            let answer = s.handle_http(headers("tools/list", None), body).await;
            assert_eq!(code(&answer), (400, -32602));
        }
    }

    #[tokio::test]
    async fn an_unknown_version_or_method_is_named_as_such() {
        let s = server();
        let bare = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let future = Headers {
            version: Some("2031-01-01"),
            ..headers("tools/list", None)
        };
        let answer = s.handle_http(future, bare).await;
        assert_eq!(code(&answer), (400, -32022));
        let data = &answer.1.unwrap()["error"]["data"];
        assert_eq!(data["requested"], "2031-01-01");
        assert!(data["supported"].as_array().unwrap().len() >= 2);

        let answer = s
            .handle_http(
                headers("resources/list", None),
                &modern("resources/list", json!({})),
            )
            .await;
        assert_eq!(code(&answer), (404, -32601));
        assert_eq!(
            code(&s.handle_http(Headers::default(), b"nonsense").await),
            (400, -32700)
        );
        assert_eq!(
            code(&s.handle_http(Headers::default(), b"[]").await),
            (400, -32600)
        );
    }

    #[tokio::test]
    async fn the_older_revisions_work_without_a_session() {
        let s = server();
        let init = |v: &str| {
            json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":v}})
                .to_string()
        };
        for (asked, given) in [
            ("2025-06-18", "2025-06-18"),
            ("2025-11-25", "2025-11-25"),
            ("2024-11-05", "2025-11-25"),
        ] {
            let (status, body) = s
                .handle_http(Headers::default(), init(asked).as_bytes())
                .await;
            assert_eq!(status, 200);
            assert_eq!(body.unwrap()["result"]["protocolVersion"], given);
        }
        let old = Headers {
            version: Some("2025-06-18"),
            ..Headers::default()
        };
        let ready = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert_eq!(s.handle_http(old, ready).await, (202, None));
        let list = br#"{"jsonrpc":"2.0","id":2,"method":"prompts/list"}"#;
        let (status, body) = s.handle_http(old, list).await;
        assert_eq!(status, 200);
        assert!(body.unwrap()["result"]["prompts"].is_array());
    }

    /// A server on our side must not read our files, and the tools that hand
    /// tasks to an agent of the company's own have no meaning here.
    #[tokio::test]
    async fn no_file_or_task_tool_is_offered_or_run() {
        let s = server();
        let (_, body) = s
            .handle_http(
                headers("tools/list", None),
                &modern("tools/list", json!({})),
            )
            .await;
        let result = &body.unwrap()["result"];
        assert_eq!(result["cacheScope"], "private");
        let listed: Vec<&str> = result["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                assert!(t["inputSchema"]["properties"].get("fil").is_none(), "{t}");
                t["name"].as_str().unwrap()
            })
            .collect();
        assert!(listed.contains(&"saldobalanse"));

        let hidden = [
            "bilag_last_opp",
            "utlegg_registrer",
            "bank_importer",
            "saft_analyser",
            "saft_importer",
            "kontakter_importer",
            "produkter_importer",
            "apne_poster_importer",
            "oppgaver",
            "oppgave",
            "oppgave_samtale",
            "oppgave_svar",
        ];
        assert_eq!(listed.len() + hidden.len(), crate::tool::TOOLS.len());
        let secret = std::env::temp_dir().join("regnmed-mcp-hosted-secret.txt");
        std::fs::write(&secret, "HEMMELIG").unwrap();
        for name in hidden {
            assert!(!listed.contains(&name), "{name}");
            let args = json!({"name": name, "arguments":
                {"selskap": "x", "fil": secret.to_str().unwrap(), "oppgave": "y"}});
            let (_, body) = s
                .handle_http(
                    headers("tools/call", Some(name)),
                    &modern("tools/call", args),
                )
                .await;
            let result = &body.unwrap()["result"];
            assert_eq!(result["isError"], true, "{name}");
            let text = result["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("finnes ikke her"), "{name}: {text}");
        }
        std::fs::remove_file(secret).unwrap();
    }
}
