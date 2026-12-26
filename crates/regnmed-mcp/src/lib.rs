//! MCP-server for regnmed (docs/agent.md, #102).
//!
//! **Transport, not authorization.** This is the consequence of #45's
//! decision — «tokenet beviser identitet, regnmed avgjør hva den får
//! gjøre» — and it is why this crate is small: it has no user database,
//! no API keys of its own, and no access model. The agent carries the
//! customer's own `client_credentials` client from regnid, and the
//! `integration_grant` in regnmed's database decides the rest.
//! Revocation stays one `valid_to` away.
//!
//! The same dispatcher also answers `POST /mcp` in `regnmed-api` ([`http`]),
//! where the caller is a person's own agent and the token is theirs.
//!
//! The protocol is JSON-RPC 2.0 over stdio, one object per line, written
//! by hand. That is the same choice this codebase made for PDF, pain.001,
//! EHF and SAF-T: the wire format is small, it is a specification we must
//! match exactly, and a dependency would not make it more correct — it
//! would only make it harder to see what we send.

pub mod client;
pub mod http;
pub mod role;
pub mod tool;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value, json};

use client::{Body, Client};
use tool::{Body as ToolBody, Reply, Tool};

/// What a tool call produced: the text (the API's answer, or its error
/// prose), whether it failed, and for a receipt the picture itself.
pub struct ToolOutput {
    pub text: String,
    pub failed: bool,
    pub image: Option<Image>,
}

/// A picture for the model, base64 as both MCP and the providers take it.
pub struct Image {
    pub mime: String,
    pub base64: String,
}

/// Larger than this is not sent as a picture: a phone's full-size photo
/// costs the customer's model budget for nothing a 2400 px copy would not
/// show, and providers cap the request size.
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

/// The protocol revision we implement. A client that asks for another
/// one is answered with ours, which is what the spec prescribes — the
/// client then decides whether it can live with it.
const PROTOCOL: &str = "2025-06-18";

pub struct Server {
    client: Client,
    /// The menu, read from `/me` once per server.
    menu: tokio::sync::OnceCell<Vec<&'static Tool>>,
    /// Running on regnmed's side of the wire: no files, no task queue.
    hosted: bool,
}

impl Server {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            menu: tokio::sync::OnceCell::new(),
            hosted: false,
        }
    }

    /// The server behind `/mcp`. It runs on OUR machine, so a tool that
    /// reads a file would read ours: [`tool::hosted`] says which tools exist
    /// here, and [`Server::execute_tool`] runs no other.
    pub fn hosted(client: Client) -> Self {
        Self {
            hosted: true,
            ..Self::new(client)
        }
    }

    /// Handles one JSON-RPC message. `None` means "no reply" — a
    /// notification, which must never be answered.
    pub async fn handle(&self, message: Value) -> Option<Value> {
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        // A notification has no id. Per JSON-RPC, answering one is an
        // error on our side, so the shape of the message decides, not a
        // list of method names we would have to keep current.
        let id = message.get("id").cloned()?;
        let params = message
            .get("params")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        let response = match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL,
                "capabilities": { "tools": {}, "prompts": {} },
                "serverInfo": server_info(),
                "instructions": INSTRUCTIONS,
            })),
            "ping" => Ok(json!({})),
            _ => self.answer(method, &params).await,
        };

        Some(match response {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({
                "jsonrpc": "2.0", "id": id,
                "error": { "code": error.code(), "message": error.to_string() },
            }),
        })
    }

    /// The methods every transport and revision share.
    async fn answer(
        &self,
        method: &str,
        params: &Map<String, Value>,
    ) -> Result<Value, ProtocolError> {
        match method {
            "tools/list" => {
                Ok(json!({ "tools": tool_list(&self.offered_tools().await, self.hosted) }))
            }
            "prompts/list" => Ok(json!({ "prompts": prompt_list(self.hosted) })),
            "prompts/get" => get_prompt(params, self.hosted),
            "tools/call" => self.call(params).await,
            annet => Err(ProtocolError::UnknownMethod(annet.to_string())),
        }
    }

    /// Runs a tool.
    ///
    /// A failing CALL is not a protocol error: it comes back as tool
    /// content with `isError`, so the model reads regnmed's own message
    /// and can act on it. That is deliberate — the API's errors say what
    /// to do ("hovedboken inneholder N bilag utenfor importjournalen",
    /// "selskapet var ikke mva-registrert …"), and turning them into a
    /// JSON-RPC error code would throw away the only part an agent can
    /// use.
    async fn call(&self, params: &Map<String, Value>) -> Result<Value, ProtocolError> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ProtocolError::UgyldigParam("mangler «name»".into()))?;
        let tool = match self.offered_tool(name).await {
            None => return Err(ProtocolError::UnknownTool(name.to_string())),
            Some(Err(why)) => return Ok(text_response(&why, true)),
            Some(Ok(tool)) => tool,
        };
        let args = params
            .get("arguments")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        let out = self.execute_tool(tool, args).await;
        let mut response = text_response(&out.text, out.failed);
        if let Some(image) = out.image {
            response["content"]
                .as_array_mut()
                .expect("content")
                .push(json!({
                    "type": "image", "data": image.base64, "mimeType": image.mime,
                }));
        }
        Ok(response)
    }

    /// The tools this agent is offered: those whose right `/me` says it
    /// holds — in the server's company, or in any of them when the
    /// server is not tied to one. Both rails list tools through this, so
    /// a role sees the same menu over MCP and in the hosted worker.
    ///
    /// shortcut: if `/me` cannot be read the whole table is offered, and
    /// not remembered — the API still refuses what the role does not
    /// cover, and a broken token fails on the first call anyway.
    ///
    /// shortcut: read once per server, so an agent re-roled mid-session
    /// sees its new menu on its next task (worker) or after a restart
    /// (MCP). The API applies the new role at once either way; re-read
    /// on `notifications/tools/list_changed` if that ever matters.
    pub async fn offered_tools(&self) -> Vec<&'static Tool> {
        if let Some(menu) = self.menu.get() {
            return menu.clone();
        }
        let me = match self.client.call("GET", "/me", &[], None).await {
            Ok((200, text)) => serde_json::from_str::<Value>(&text).ok(),
            _ => None,
        };
        let Some(companies) = me.as_ref().and_then(|m| m["companies"].as_array()) else {
            return tool::TOOLS
                .iter()
                .filter(|t| !self.hosted || tool::hosted(t))
                .collect();
        };
        let rights: Vec<String> = companies
            .iter()
            .filter(|c| {
                self.client.company.as_deref().is_none_or(|id| {
                    c["company_id"]
                        .as_str()
                        .is_some_and(|c| c.eq_ignore_ascii_case(id))
                })
            })
            .filter_map(|c| c["rettigheter"].as_array())
            .flatten()
            .filter_map(|r| r.as_str().map(str::to_string))
            .collect();
        let mut menu = tool::offered(&rights);
        menu.retain(|t| !self.hosted || tool::hosted(t));
        let _ = self.menu.set(menu.clone());
        menu
    }

    /// A tool from this agent's menu. A tool the role was not offered is
    /// refused here, in words the model can act on, instead of costing
    /// it a turn and a rate-limit slot to learn the same from the API.
    /// `Err` is that text; an unknown name is `None` inside it.
    pub async fn offered_tool(&self, name: &str) -> Option<Result<&'static Tool, String>> {
        let tool = tool::find(name)?;
        // One server per request there, so the menu would cost every call an
        // extra `/me`. The API refuses what the role does not cover.
        if self.hosted {
            return Some(Ok(tool));
        }
        Some(
            if self.offered_tools().await.iter().any(|t| t.name == name) {
                Ok(tool)
            } else {
                Err(format!(
                    "verktøyet «{name}» hører ikke til rollen din. Kall `selskaper` for å se \
                     hva rollen dekker, eller spør med `oppgave_svar`."
                ))
            },
        )
    }

    /// Runs a tool and returns its text plus whether it failed. Public
    /// because the hosted agent worker (docs/agent.md §8.3) executes the
    /// same tools over HTTP instead of over stdio: the transport differs,
    /// the dispatch must not, or the two rails would drift apart in
    /// exactly the place where that is hardest to notice.
    pub async fn execute_tool(&self, v: &Tool, args: Map<String, Value>) -> ToolOutput {
        let result = if self.hosted && !tool::hosted(v) {
            Err(anyhow!(
                "verktøyet «{}» finnes ikke her. En fil laster personen opp selv i portalen; \
                 et spørsmål stiller du i samtalen.",
                v.name
            ))
        } else if v.reply == Reply::Image {
            self.fetch_image(v, args).await
        } else {
            self.execute(v, args).await.map(|text| (text, None))
        };
        match result {
            Ok((text, image)) => ToolOutput {
                text,
                failed: false,
                image,
            },
            Err(error) => ToolOutput {
                text: format!("{error:#}"),
                failed: true,
                image: None,
            },
        }
    }

    /// A file the model should see. A picture comes back as the picture;
    /// anything else (a PDF) as a sentence saying what to use instead.
    async fn fetch_image(
        &self,
        v: &Tool,
        mut args: Map<String, Value>,
    ) -> Result<(String, Option<Image>)> {
        let path = fill_path(v.path, &mut args, self.client.company.as_deref())?;
        let (status, content_type, bytes) = self
            .client
            .call_bytes(&path)
            .await
            .with_context(|| format!("kallet til GET {path} nådde ikke fram"))?;
        if !(200..300).contains(&status) {
            bail!(
                "GET {path} svarte {status}: {}",
                String::from_utf8_lossy(&bytes)
            );
        }
        let mime = content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if !matches!(
            mime.as_str(),
            "image/jpeg" | "image/png" | "image/webp" | "image/gif"
        ) {
            return Ok((
                format!(
                    "Kvitteringen er {mime}, ikke et bilde. Bruk `utlegg_forslag` for det                      regnmed leser av den, eller spør et menneske."
                ),
                None,
            ));
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            return Ok((
                format!(
                    "Bildet er for stort til å vises ({} MB). Bruk `utlegg_forslag`.",
                    bytes.len() / (1024 * 1024)
                ),
                None,
            ));
        }
        use base64::Engine;
        Ok((
            "Kvitteringen følger som bilde. Les dato, totalbeløpet med mva og hvem som ble              betalt; skriv bare det du faktisk ser."
                .to_string(),
            Some(Image {
                mime,
                base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
            }),
        ))
    }

    async fn execute(&self, v: &Tool, mut args: Map<String, Value>) -> Result<String> {
        let path = fill_path(v.path, &mut args, self.client.company.as_deref())?;
        let (body, query) = build_body(v, args)?;
        let (status, text) = self
            .client
            .call(v.method, &path, &query, body)
            .await
            .with_context(|| format!("kallet til {} {path} nådde ikke fram", v.method))?;
        if (200..300).contains(&status) {
            return Ok(if text.is_empty() {
                "{}".to_string()
            } else {
                with_kroner(text)
            });
        }
        // The status is part of the message: 404 means "no access or no
        // such thing" (the API never distinguishes, by design), 403 means
        // "you have access but not enough", 429 means slow down.
        bail!("{} {path} svarte {status}: {text}", v.method)
    }
}

/// Every integer `<x>_ore` field in an answer gets a sibling `<x>_kr`
/// with the amount written out in kroner ("1 117,75"). Tried in prod: a
/// model read `balance_ore: 111775` as 111 775 kr, and kept repeating it,
/// though the prompt says amounts are øre. With the kroner beside it there
/// is no division left to get wrong. The øre field stays: it is what a
/// write takes. A body that is not JSON passes through untouched.
fn with_kroner(text: String) -> String {
    fn walk(v: &mut Value) {
        match v {
            Value::Object(map) => {
                let mut added = Vec::new();
                for (k, v) in map.iter() {
                    let (Some(stem), Some(ore)) = (k.strip_suffix("_ore"), v.as_i64()) else {
                        continue;
                    };
                    let kr = format!("{stem}_kr");
                    if !stem.is_empty() && !map.contains_key(&kr) {
                        added.push((kr, json!(kroner(ore))));
                    }
                }
                map.values_mut().for_each(walk);
                map.extend(added);
            }
            Value::Array(items) => items.iter_mut().for_each(walk),
            _ => {}
        }
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(mut v) => {
            walk(&mut v);
            v.to_string()
        }
        Err(_) => text,
    }
}

/// Øre as Norwegians write kroner: "1 117,75", "-80 471,00".
fn kroner(ore: i64) -> String {
    let abs = ore.unsigned_abs();
    let whole = (abs / 100).to_string();
    let mut grouped = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            grouped.push(' ');
        }
        grouped.push(c);
    }
    let sign = if ore < 0 { "-" } else { "" };
    format!("{sign}{grouped},{:02}", abs % 100)
}

/// What a client shows the model before it has called anything. Short on
/// purpose: the real instructions are the role prompts, and a long
/// preamble here competes with them for a small model's attention.
const INSTRUCTIONS: &str = "regnmed er et norsk regnskapssystem. Hovedboken er append-only: \
    det som er bokført kan ikke endres, bare motposteres. Beløp er heltall øre (positivt = debet, \
    negativt = kredit), datoer er YYYY-MM-DD. Kall `selskaper` først for å se hva du har tilgang \
    til, og `oppgaver` for å se hva du er bedt om. Hent prompten for rollen din med prompts/get \
    (regnskapsforer, bokforer, ansatt, migrering) før du gjør noe annet.";

/// The same for an agent a person has connected to `/mcp`. Clients may cut
/// this at 512 characters, so what must be known comes first.
const HOSTED_INSTRUCTIONS: &str = "regnmed er et norsk regnskapssystem. Du handler for personen \
    som koblet deg til, i bedriftens lovpålagte regnskap. Kall `selskaper` først: den gir \
    selskapets id og hva du har lov til. Det som er bokført kan ikke endres, bare motposteres, \
    så bekreft med personen før du bokfører eller fakturerer. Beløp er heltall øre (positivt = \
    debet, negativt = kredit), datoer er YYYY-MM-DD. Gjett aldri et tall: spør i samtalen. \
    Hent gjerne prompten for arbeidet du skal gjøre (regnskapsforer, bokforer, ansatt) med \
    prompts/get. Du kan ikke godkjenne noe, og filer laster personen opp selv i portalen.";

/// Goes before a role prompt over `/mcp`. The prompts are written for the
/// company's own agent, which works alone from a task queue.
const HOSTED_PREAMBLE: &str = "DU ER KOBLET TIL AV PERSONEN DU SNAKKER MED. Dette går foran det \
    som står under:\n\n\
    - Du handler for denne personen, med personens tilgang. Timer og utlegg du fører, er \
    personens egne: bruk `person_id` fra `selskaper`, og før dem ikke for andre.\n\
    - `oppgaver`, `oppgave_samtale` og `oppgave_svar` finnes ikke her. Personen gir deg \
    oppgaven i samtalen, og der spør og svarer du også.\n\
    - Verktøy som tar en fil, finnes ikke her. Be personen laste filen opp i portalen: et \
    bilag i innboksen, en kvittering under Utlegg, et kontoutdrag under Bank.\n\
    - `utlegg_mottakere` hører til den som godkjenner utlegg, og du godkjenner ingenting.\n\
    - Bekreft med personen før du bokfører, fakturerer eller låser noe.\n\n";

fn server_info() -> Value {
    json!({ "name": "regnmed", "version": env!("CARGO_PKG_VERSION") })
}

fn text_response(text: &str, error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": error,
    })
}

fn tool_list(tools: &[&Tool], hosted: bool) -> Vec<Value> {
    tools
        .iter()
        .map(|v| {
            // Written out in tool.rs and parsed here. If this ever failed
            // the tool would be unusable, so the schemas are unit-tested as
            // JSON rather than guarded at runtime.
            let mut schema = serde_json::from_str::<Value>(&tool::schema(v))
                .unwrap_or_else(|_| json!({"type": "object"}));
            // No server-wide company there: every call names one.
            if hosted && schema["properties"].get("selskap").is_some() {
                schema["properties"]["selskap"]["description"] =
                    json!("Selskapets id (uuid), `company_id` fra `selskaper`.");
                match schema["required"].as_array_mut() {
                    Some(required) => required.push(json!("selskap")),
                    None => schema["required"] = json!(["selskap"]),
                }
            }
            json!({
                "name": v.name,
                "description": v.description,
                "inputSchema": schema,
                "annotations": {
                    "readOnlyHint": v.method == "GET",
                    "destructiveHint": tool::irreversible(v),
                    "openWorldHint": matches!(v.name, "nettside" | "bank_hent"),
                },
            })
        })
        .collect()
}

/// `migrering` is built on importing files, so it is not a hosted prompt.
fn roles(hosted: bool) -> impl Iterator<Item = &'static role::RolePrompt> {
    role::ROLES
        .iter()
        .filter(move |r| !hosted || r.name != "migrering")
}

fn prompt_list(hosted: bool) -> Vec<Value> {
    roles(hosted)
        .map(|r| json!({ "name": r.name, "description": r.description }))
        .collect()
}

fn get_prompt(params: &Map<String, Value>, hosted: bool) -> Result<Value, ProtocolError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ProtocolError::UgyldigParam("mangler «name»".into()))?;
    let role = roles(hosted).find(|r| r.name == name).ok_or_else(|| {
        let choice: Vec<&str> = roles(hosted).map(|r| r.name).collect();
        ProtocolError::UgyldigParam(format!(
            "ingen rolle «{name}» — velg en av: {}",
            choice.join(", ")
        ))
    })?;
    let mut text = role::prompt(name).unwrap_or_default();
    if hosted {
        text.insert_str(0, HOSTED_PREAMBLE);
    }
    Ok(json!({
        "description": role.description,
        "messages": [{
            "role": "user",
            "content": { "type": "text", "text": text },
        }],
    }))
}

/// Substitutes `{name}` in the path from the arguments, consuming them.
///
/// `selskap` falls back to the one the server was started for, so an
/// agent working one company never has to carry a uuid around.
fn fill_path(
    mal: &str,
    args: &mut Map<String, Value>,
    standard_selskap: Option<&str>,
) -> Result<String> {
    let mut path = mal.to_string();
    while let Some(start) = path.find('{') {
        let end = path[start..]
            .find('}')
            .ok_or_else(|| anyhow!("ubalansert sti-mal: {mal}"))?
            + start;
        let felt = path[start + 1..end].to_string();
        let value = match args.remove(&felt) {
            Some(Value::String(s)) => s,
            Some(Value::Null) | None if felt == "selskap" => {
                standard_selskap.map(str::to_string).ok_or_else(|| {
                    anyhow!(
                        "selskap mangler — oppgi «selskap» i kallet, eller start serveren med \
                         REGNMED_COMPANY satt"
                    )
                })?
            }
            Some(annet) if !annet.is_null() => annet.to_string(),
            _ => bail!("«{felt}» mangler i kallet"),
        };
        path.replace_range(start..=end, &segment(&felt, &value)?);
    }
    Ok(path)
}

/// One value as ONE segment of the path. The values are a model's, and a
/// model reads documents strangers have sent: `x/../../me` must be a company
/// that does not exist, not another endpoint than the tool's.
fn segment(field: &str, value: &str) -> Result<String> {
    if matches!(value, "" | "." | "..") {
        bail!("«{field}» er ikke en gyldig verdi");
    }
    Ok(value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect())
}

/// A request body and the query parameters that go with it.
type Foresporsel = (Option<Body>, Vec<(String, String)>);

/// Turns the remaining arguments into a body and a query string.
fn build_body(v: &Tool, mut args: Map<String, Value>) -> Result<Foresporsel> {
    match v.body {
        ToolBody::None => Ok((None, query(args))),
        ToolBody::Json => Ok((Some(Body::Json(Value::Object(args))), Vec::new())),
        ToolBody::File => {
            let path = filepath(&mut args)?;
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("kunne ikke lese {path}"))?;
            // The one endpoint that takes both a file and structured
            // data: the SAF-T import's `{file, mapping}` envelope.
            match args.remove("mapping") {
                Some(mapping) if !mapping.is_null() => Ok((
                    Some(Body::Json(json!({ "file": text, "mapping": mapping }))),
                    query(args),
                )),
                _ => Ok((
                    Some(Body::Raw {
                        bytes: text.into_bytes(),
                        content_type: content_type(&path).to_string(),
                    }),
                    query(args),
                )),
            }
        }
        ToolBody::FileBinary => {
            let path = filepath(&mut args)?;
            let bytes = std::fs::read(&path).with_context(|| format!("kunne ikke lese {path}"))?;
            let mut q = query(args);
            if !q.iter().any(|(k, _)| k == "filename") {
                q.push(("filename".to_string(), filename(&path)));
            }
            // The hash the API verifies and dedupes on: a retry after a
            // lost reply is then a no-op instead of a second bilag.
            use sha2::{Digest, Sha256};
            q.push(("sha256".to_string(), hex::encode(Sha256::digest(&bytes))));
            Ok((
                Some(Body::Raw {
                    bytes,
                    content_type: content_type(&path).to_string(),
                }),
                q,
            ))
        }
    }
}

fn filepath(args: &mut Map<String, Value>) -> Result<String> {
    match args.remove("fil") {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s),
        _ => bail!("«fil» mangler — oppgi full sti til filen på denne maskinen"),
    }
}

fn filename(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "vedlegg".to_string())
}

/// The API stores an inbox document with the type it arrived as, and
/// decides whether an import body is XML or a JSON envelope from the
/// same header — so this is not cosmetic.
fn content_type(path: &str) -> &'static str {
    let lav = path.to_ascii_lowercase();
    match lav.rsplit('.').next() {
        Some("xml") => "application/xml",
        Some("csv") => "text/csv",
        Some("json") => "application/json",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("txt") => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Query parameters from whatever arguments are left. `null` is dropped
/// rather than sent as the string "null" — a model that fills every
/// optional field with null is common, and it should not change the
/// request.
fn query(args: Map<String, Value>) -> Vec<(String, String)> {
    args.into_iter()
        .filter_map(|(k, v)| match v {
            Value::Null => None,
            Value::String(s) => Some((k, s)),
            annet => Some((k, annet.to_string())),
        })
        .collect()
}

enum ProtocolError {
    UnknownMethod(String),
    UnknownTool(String),
    UgyldigParam(String),
}

impl ProtocolError {
    fn is_unknown_method(&self) -> bool {
        matches!(self, Self::UnknownMethod(_))
    }

    fn code(&self) -> i32 {
        match self {
            // JSON-RPC's own codes: an unknown method is -32601, bad
            // parameters are -32602.
            Self::UnknownMethod(_) => -32601,
            Self::UnknownTool(_) | Self::UgyldigParam(_) => -32602,
        }
    }
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownMethod(m) => write!(f, "ukjent metode «{m}»"),
            Self::UnknownTool(n) => write!(f, "ukjent verktøy «{n}»"),
            Self::UgyldigParam(m) => write!(f, "{m}"),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_ore_field_gets_its_kroner_beside_it() {
        assert_eq!(super::kroner(111775), "1 117,75");
        assert_eq!(super::kroner(-8047100), "-80 471,00");
        assert_eq!(super::kroner(5), "0,05");
        assert_eq!(super::kroner(0), "0,00");
        let out: Value = serde_json::from_str(&super::with_kroner(
            r#"{"accounts":[{"number":"1920","balance_ore":111775}],
                "unmatched_bank":[{"amount_ore":-550,"suggestions":[{"amount_ore":-550}]}],
                "ledger_at_statement_ore":null,"total_ore":1,"total_kr":"egen","ore":7}"#
                .to_string(),
        ))
        .unwrap();
        assert_eq!(out["accounts"][0]["balance_kr"], "1 117,75");
        assert_eq!(
            out["accounts"][0]["balance_ore"], 111775,
            "øre stays: a write takes it"
        );
        assert_eq!(out["unmatched_bank"][0]["amount_kr"], "-5,50");
        assert_eq!(
            out["unmatched_bank"][0]["suggestions"][0]["amount_kr"],
            "-5,50"
        );
        assert!(
            out.get("ledger_at_statement_kr").is_none(),
            "no amount, no kroner"
        );
        assert_eq!(
            out["total_kr"], "egen",
            "an existing field is never overwritten"
        );
        assert!(out.get("_kr").is_none());
        assert_eq!(super::with_kroner("ikke json".into()), "ikke json");
    }

    use super::*;

    fn args(json: Value) -> Map<String, Value> {
        json.as_object().unwrap().clone()
    }

    #[test]
    fn the_path_takes_its_values_from_the_arguments() {
        let mut a = args(json!({"selskap": "abc", "dokument": "doc-1", "status": "ny"}));
        let path = fill_path(
            "/companies/{selskap}/inbox/{dokument}/forslag",
            &mut a,
            None,
        )
        .unwrap();
        assert_eq!(path, "/companies/abc/inbox/doc-1/forslag");
        // What the path consumed is gone; the rest becomes the query.
        assert_eq!(a.len(), 1);
        assert_eq!(query(a), vec![("status".to_string(), "ny".to_string())]);
    }

    #[test]
    fn a_value_stays_one_segment_of_the_path() {
        let path = |v: &str| {
            fill_path(
                "/companies/{selskap}/settings",
                &mut args(json!({"selskap": v})),
                None,
            )
        };
        assert_eq!(
            path("x/../../me?a#b").unwrap(),
            "/companies/x%2F..%2F..%2Fme%3Fa%23b/settings"
        );
        assert_eq!(path("%2e%2e").unwrap(), "/companies/%252e%252e/settings");
        assert_eq!(path("år 1").unwrap(), "/companies/%C3%A5r%201/settings");
        for bad in ["", ".", ".."] {
            assert!(path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_hosted_texts_are_norwegian_and_name_real_tools() {
        for text in [HOSTED_INSTRUCTIONS, HOSTED_PREAMBLE] {
            assert_eq!(role::english_in_prose(text), None);
            for name in text.split('`').skip(1).step_by(2) {
                assert!(tool::find(name).is_some() || name == "person_id", "{name}");
            }
        }
        let asked = |hosted, name: &str| get_prompt(&args(json!({"name": name})), hosted);
        let text = |v: Value| v["messages"][0]["content"]["text"].to_string();
        assert!(text(asked(true, "bokforer").ok().unwrap()).contains("KOBLET TIL AV PERSONEN"));
        assert!(!text(asked(false, "bokforer").ok().unwrap()).contains("KOBLET TIL AV PERSONEN"));
        assert!(asked(true, "migrering").is_err());
        assert!(asked(false, "migrering").is_ok());
    }

    #[test]
    fn the_company_falls_back_to_the_one_the_server_was_started_for() {
        let mut a = Map::new();
        let path = fill_path("/companies/{selskap}/vouchers", &mut a, Some("fast-id")).unwrap();
        assert_eq!(path, "/companies/fast-id/vouchers");

        // And says so when there is none, rather than calling
        // /companies//vouchers and reporting a 404 the agent cannot act on.
        let mut a = Map::new();
        let error = fill_path("/companies/{selskap}/vouchers", &mut a, None).unwrap_err();
        assert!(format!("{error}").contains("REGNMED_COMPANY"), "{error}");
    }

    /// A model that fills every optional property with null must not
    /// change the request — `?from=null` is a 400 nobody can diagnose.
    #[test]
    fn nulls_are_dropped_rather_than_sent() {
        let a = args(json!({"from": "2026-01-01", "to": null, "limit": 50}));
        let mut q = query(a);
        q.sort();
        assert_eq!(
            q,
            vec![
                ("from".to_string(), "2026-01-01".to_string()),
                ("limit".to_string(), "50".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn notifications_are_never_answered() {
        let server = Server::new(probe_client().await);
        assert!(
            server
                .handle(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn initialize_lists_what_we_can_do() {
        let server = Server::new(probe_client().await);
        let response = server
            .handle(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                            "params": {"protocolVersion": "2024-11-05"}}))
            .await
            .unwrap();
        assert_eq!(response["result"]["protocolVersion"], PROTOCOL);
        assert!(response["result"]["capabilities"]["tools"].is_object());
        assert!(response["result"]["capabilities"]["prompts"].is_object());

        let response = server
            .handle(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
            .await
            .unwrap();
        let tool = response["result"]["tools"].as_array().unwrap();
        assert_eq!(tool.len(), tool::TOOLS.len());
        // Every schema reached the wire as an object, not as the fallback.
        for v in tool {
            assert_eq!(v["inputSchema"]["type"], "object", "{v}");
        }

        let response = server
            .handle(json!({"jsonrpc": "2.0", "id": 3, "method": "prompts/get",
                            "params": {"name": "migrering"}}))
            .await
            .unwrap();
        let text = response["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("GJETT ALDRI ET TALL"));

        // An unknown method is a JSON-RPC error, not a tool error.
        let response = server
            .handle(json!({"jsonrpc": "2.0", "id": 4, "method": "resources/list"}))
            .await
            .unwrap();
        assert_eq!(response["error"]["code"], -32601);

        // An unknown TOOL is a parameter error with the name in it.
        let response = server
            .handle(json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
                            "params": {"name": "slett_hovedboken"}}))
            .await
            .unwrap();
        assert_eq!(response["error"]["code"], -32602);
        assert!(
            response["error"]["message"]
                .as_str()
                .unwrap()
                .contains("slett_hovedboken")
        );
    }

    /// Listing tools and prompts spends no credentials, so the test
    /// server is built with a static token it never uses. The port is
    /// one nothing listens on: a test that reached the network would be
    /// a test of somebody's API, not of this dispatcher.
    async fn probe_client() -> Client {
        unsafe {
            std::env::set_var("REGNMED_TOKEN", "test");
            std::env::set_var("REGNMED_API", "http://127.0.0.1:1");
        }
        Client::from_env().await.unwrap()
    }
}
