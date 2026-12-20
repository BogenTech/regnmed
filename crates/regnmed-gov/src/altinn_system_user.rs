//! Asking a customer to approve regnmed as a system in Altinn (docs/gov.md).
//!
//! regnmed sends a request, and someone with authority at the customer
//! approves it at the `confirmUrl`. Only then can Maskinporten issue a
//! system user token for that company.
//!
//! An accounting firm approves a **client system user** the same way
//! ([`SystemUserClient::create_agent`]), with ONE access package, and then
//! delegates its clients to it in Altinn. [`SystemUserClient::delegated_clients`]
//! asks Altinn which clients that is.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::maskinporten::{AGENT_EXTERNAL_REF, TokenProvider};

pub const SCOPES: &str =
    "altinn:authentication/systemuser.request.write altinn:authentication/systemuser.request.read";

/// What listing a client system user's clients needs, on a token of its own
/// so a missing grant cannot break the requests above.
pub const CLIENTS_SCOPE: &str = "altinn:accessmanagement/authorizedparties";

/// The packages a firm's client system user may ask for: the three the ER
/// role «Regnskapsfører» carries. Packages on a client system user are AND,
/// so a request asks for exactly one (docs/gov.md, regel 1).
pub const AGENT_PACKAGES: [&str; 3] = [
    "regnskapsforer-med-signeringsrettighet",
    "regnskapsforer-uten-signeringsrettighet",
    "regnskapsforer-lonn",
];

/// What a company reporting for itself grants regnmed: every resource in the
/// system's `rights` (scripts/altinn-system.py), so a customer who connects
/// once can use everything regnmed files or fetches. A test keeps the two
/// lists equal.
pub const RESOURCES: [&str; 10] = [
    "ske-innrapportering-amelding",
    "ske-skattekort-til-arbeidsgiver",
    "ske-innrapportering-aksjonaerregisteroppgave",
    "ske-informasjon-om-trekkpaalegg",
    "ske-kontroll",
    "app_skd_formueinntekt-skattemelding-v2",
    crate::contractor_payments::RESOURCE,
    crate::deadlines::RESOURCE,
    // Nav's inntektsmelding for sykepenger (#184, docs/inntektsmelding.md).
    "nav_sykepenger_inntektsmelding",
    // Nav's settlement report for refunds, former K27 (#490).
    crate::nav_settlement::RESOURCE,
];

const EXISTING_SYSTEM_USER: &str = "AUTH-00004";
const ALREADY_ACCEPTED: &str = "AUTH-00006";
const UNKNOWN_REQUEST: &str = "AUTH-00010";

pub struct SystemUserClient {
    /// `https://platform.tt02.altinn.no` in test.
    pub platform_url: String,
    pub system_id: String,
    http: reqwest::Client,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SystemUserRequest {
    pub id: String,
    pub status: String,
    #[serde(default)]
    pub confirm_url: Option<String>,
    /// What the request asks for, in the shape [`SystemUserClient::create`]
    /// sends. `None` when Altinn leaves it out. A change request calls it
    /// `requiredRights`.
    #[serde(default, alias = "requiredRights")]
    pub rights: Option<Vec<Value>>,
}

impl SystemUserRequest {
    /// False when the request asks for a different set than [`RESOURCES`],
    /// as one filed before regnmed added a right does: approving it would
    /// give a system user without that right. Missing or unreadable rights
    /// count as current.
    pub fn asks_for_current_rights(&self) -> bool {
        // A shape we cannot read must not mark every open request outdated.
        let Some(mut asked) = self.resources() else {
            return true;
        };
        let mut current = RESOURCES.to_vec();
        asked.sort_unstable();
        asked.dedup();
        current.sort_unstable();
        asked == current
    }

    /// The resource ids asked for; `None` when Altinn left them out or sent
    /// a shape we cannot read.
    pub fn resources(&self) -> Option<Vec<&str>> {
        let asked: Vec<&str> = self
            .rights
            .as_ref()?
            .iter()
            .flat_map(|r| r["resource"].as_array().into_iter().flatten())
            .filter(|a| a["id"] == "urn:altinn:resource")
            .filter_map(|a| a["value"].as_str())
            .collect();
        (!asked.is_empty()).then_some(asked)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateOutcome {
    Requested(SystemUserRequest),
    /// The company has already approved this system.
    AlreadyApproved,
}

impl SystemUserClient {
    pub fn new(platform_url: impl Into<String>, system_id: impl Into<String>) -> Self {
        Self {
            platform_url: platform_url.into().trim_end_matches('/').to_string(),
            system_id: system_id.into(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("a TLS backend"),
        }
    }

    /// Defaults to the TEST environment: production is opted into.
    pub fn from_env() -> Self {
        Self::new(
            std::env::var("ALTINN_PLATFORM_URL")
                .unwrap_or_else(|_| "https://platform.tt02.altinn.no".into()),
            std::env::var("ALTINN_SYSTEM_ID").unwrap_or_else(|_| "935115086_regnmed".into()),
        )
    }

    fn url(&self, suffix: &str) -> String {
        format!(
            "{}/authentication/api/v1/systemuser/request/vendor{suffix}",
            self.platform_url
        )
    }

    fn change_url(&self, suffix: &str) -> String {
        format!(
            "{}/authentication/api/v1/systemuser/changerequest/vendor{suffix}",
            self.platform_url
        )
    }

    pub async fn create(
        &self,
        tokens: &TokenProvider,
        orgnumber: &str,
        redirect_url: Option<&str>,
    ) -> Result<CreateOutcome> {
        anyhow::ensure!(
            regnmed_core::orgnumber::is_valid(orgnumber),
            "invalid org number: {orgnumber}"
        );
        let mut body = json!({
            "systemId": self.system_id,
            "partyOrgNo": orgnumber,
            "rights": rights(),
        });
        if let Some(url) = redirect_url {
            body["redirectUrl"] = url.into();
        }
        self.post(tokens, self.url(""), body).await
    }

    /// AUTH-00004 and AUTH-00006 both say the system user exists. For a
    /// client system user that is read from (system, org, externalRef), so it
    /// is ours; should AUTH-00004 turn out to mean the firm's OWN standard
    /// system user in TT02, the client listing is refused and the clients
    /// stay empty (docs/gov.md, «Gjenstår»).
    async fn post(
        &self,
        tokens: &TokenProvider,
        url: String,
        body: Value,
    ) -> Result<CreateOutcome> {
        let response = self
            .http
            .post(url)
            .bearer_auth(tokens.token().await?)
            .header("accept", "application/json")
            .json(&body)
            .send()
            .await
            .context("requesting an Altinn system user")?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if status.is_success() {
            return parse_request(&text).map(CreateOutcome::Requested);
        }
        let error: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if error["code"] == ALREADY_ACCEPTED || error["code"] == EXISTING_SYSTEM_USER {
            return Ok(CreateOutcome::AlreadyApproved);
        }
        bail!("Altinn refused the system user request: {status}: {text}");
    }

    /// Asks `firm_orgnumber` to approve a client system user with one of
    /// [`AGENT_PACKAGES`].
    pub async fn create_agent(
        &self,
        tokens: &TokenProvider,
        firm_orgnumber: &str,
        package: &str,
        redirect_url: Option<&str>,
    ) -> Result<CreateOutcome> {
        anyhow::ensure!(
            regnmed_core::orgnumber::is_valid(firm_orgnumber),
            "invalid org number: {firm_orgnumber}"
        );
        anyhow::ensure!(
            AGENT_PACKAGES.contains(&package),
            "not a client package: {package}"
        );
        let mut body = json!({
            "externalRef": AGENT_EXTERNAL_REF,
            "systemId": self.system_id,
            "partyOrgNo": firm_orgnumber,
            "accessPackages": [{ "urn": format!("urn:altinn:accesspackage:{package}") }],
        });
        if let Some(url) = redirect_url {
            body["redirectUrl"] = url.into();
        }
        self.post(tokens, self.url("/agent"), body).await
    }

    /// `None` when Altinn no longer has the request, as after a timeout.
    pub async fn status(
        &self,
        tokens: &TokenProvider,
        id: &str,
    ) -> Result<Option<SystemUserRequest>> {
        self.status_at(tokens, self.url(&format!("/{id}"))).await
    }

    /// [`Self::status`] for a client system user request.
    pub async fn agent_status(
        &self,
        tokens: &TokenProvider,
        id: &str,
    ) -> Result<Option<SystemUserRequest>> {
        self.status_at(tokens, self.url(&format!("/agent/{id}")))
            .await
    }

    /// The id of `orgnumber`'s standard system user for this system, `None`
    /// when it has none. Altinn's answer carries no rights (TT02, 2026-12-03).
    pub async fn system_user_id(
        &self,
        tokens: &TokenProvider,
        orgnumber: &str,
    ) -> Result<Option<String>> {
        anyhow::ensure!(
            regnmed_core::orgnumber::is_valid(orgnumber),
            "invalid org number: {orgnumber}"
        );
        let response = self
            .http
            .get(format!(
                "{}/authentication/api/v1/systemuser/vendor/byquery",
                self.platform_url
            ))
            .query(&[("system-id", self.system_id.as_str()), ("orgno", orgnumber)])
            .bearer_auth(tokens.token().await?)
            .header("accept", "application/json")
            .send()
            .await
            .context("looking up the Altinn system user")?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            bail!("Altinn could not look up the system user: {status}: {text}");
        }
        let found: Value = serde_json::from_str(&text).context("reading the system user")?;
        Ok(found["id"].as_str().map(str::to_string))
    }

    /// Asks the company to approve every right in [`RESOURCES`] on an
    /// existing system user. Altinn creates the request even when the system
    /// user already has them all (TT02, 2026-12-03); approving leaves the
    /// rights it already has alone.
    pub async fn create_change(
        &self,
        tokens: &TokenProvider,
        system_user_id: &str,
        redirect_url: Option<&str>,
    ) -> Result<SystemUserRequest> {
        let mut body = json!({ "requiredRights": rights() });
        if let Some(url) = redirect_url {
            body["redirectUrl"] = url.into();
        }
        let correlation_id = uuid::Uuid::new_v4().to_string();
        let response = self
            .http
            .post(self.change_url(""))
            .query(&[
                ("correlation-id", correlation_id.as_str()),
                ("system-user-id", system_user_id),
            ])
            .bearer_auth(tokens.token().await?)
            .header("accept", "application/json")
            .json(&body)
            .send()
            .await
            .context("requesting an Altinn system user change")?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("Altinn refused the change request: {status}: {text}");
        }
        parse_request(&text)
    }

    /// [`Self::status`] for a change request.
    pub async fn change_status(
        &self,
        tokens: &TokenProvider,
        id: &str,
    ) -> Result<Option<SystemUserRequest>> {
        self.status_at(tokens, self.change_url(&format!("/{id}")))
            .await
    }

    async fn status_at(
        &self,
        tokens: &TokenProvider,
        url: String,
    ) -> Result<Option<SystemUserRequest>> {
        let response = self
            .http
            .get(url)
            .bearer_auth(tokens.token().await?)
            .header("accept", "application/json")
            .send()
            .await
            .context("reading the Altinn system user request")?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if is_unknown_request(status, &text) {
            return Ok(None);
        }
        if !status.is_success() {
            bail!("Altinn could not read the request: {status}: {text}");
        }
        parse_request(&text).map(Some)
    }

    /// Altinn answers a new request with the old one until it is deleted,
    /// and the externalRef must stay the default for tokens to find the user.
    pub async fn delete(&self, tokens: &TokenProvider, id: &str) -> Result<()> {
        let response = self
            .http
            .delete(self.url(&format!("/{id}")))
            .bearer_auth(tokens.token().await?)
            .header("accept", "application/json")
            .send()
            .await
            .context("deleting the Altinn system user request")?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if status.is_success() || is_unknown_request(status, &text) {
            return Ok(());
        }
        bail!("Altinn could not delete the request: {status}: {text}");
    }
}

/// Lists the organisations a firm's client system user acts for.
pub struct ClientsLister {
    pub platform_url: String,
    http: reqwest::Client,
}

impl ClientsLister {
    pub fn new(platform_url: impl Into<String>) -> Self {
        Self {
            platform_url: platform_url.into().trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .expect("a TLS backend"),
        }
    }

    pub fn from_env() -> Self {
        Self::new(
            std::env::var("ALTINN_PLATFORM_URL")
                .unwrap_or_else(|_| "https://platform.tt02.altinn.no".into()),
        )
    }

    /// The org numbers delegated to `firm_orgnumber`'s client system user,
    /// as Altinn sees them now. `tokens` must carry [`CLIENTS_SCOPE`].
    pub async fn delegated_clients(
        &self,
        tokens: &TokenProvider,
        firm_orgnumber: &str,
    ) -> Result<Vec<String>> {
        let maskinporten = tokens.token_for_agent(firm_orgnumber).await?;
        let altinn =
            crate::altinn_events::exchange(&self.http, &self.platform_url, &maskinporten).await?;
        let mut url = format!(
            "{}/accessmanagement/api/v1/enduser/authorizedparties?includeAccessPackages=true",
            self.platform_url
        );
        let mut orgnumbers = Vec::new();
        // Bounded, so a `next` that points back at itself cannot loop forever.
        for _ in 0..100 {
            let response = self
                .http
                .get(&url)
                .bearer_auth(&altinn)
                .header("accept", "application/json")
                .send()
                .await
                .context("listing the client system user's parties")?;
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
            {
                return Err(crate::maskinporten::Refused(format!(
                    "Altinn refused the authorized parties: {status}: {text}"
                ))
                .into());
            }
            if !status.is_success() {
                bail!("Altinn could not list the authorized parties: {status}: {text}");
            }
            let body: Value = serde_json::from_str(&text).context("reading authorized parties")?;
            collect_parties(&body, firm_orgnumber, &mut orgnumbers);
            match body["links"]["next"]
                .as_str()
                .filter(|next| !next.is_empty())
            {
                None => {
                    orgnumbers.sort();
                    orgnumbers.dedup();
                    return Ok(orgnumbers);
                }
                Some(next) => url = self.next_page(next)?,
            }
        }
        bail!("Altinn's authorized parties did not end after 100 pages")
    }

    /// The token goes along, so the next page must be on Altinn's own host.
    fn next_page(&self, next: &str) -> Result<String> {
        if next.starts_with('/') && !next.starts_with("//") {
            return Ok(format!("{}{next}", self.platform_url));
        }
        anyhow::ensure!(
            next.starts_with(&format!("{}/", self.platform_url)),
            "Altinn's next page is on another host: {next}"
        );
        Ok(next.to_string())
    }
}

/// Every live organisation in an authorizedparties answer, but never the
/// firm itself. A client's `subunits` are not clients of their own: the
/// system user is delegated by the legal entity, and regnmed's companies
/// are legal entities, so a subunit would only show up as a client with
/// no company behind it. Altinn's own example nests `data` one array
/// deeper than its prose, so any nesting is accepted.
fn collect_parties(value: &Value, firm_orgnumber: &str, out: &mut Vec<String>) {
    match value {
        Value::Array(items) => items
            .iter()
            .for_each(|v| collect_parties(v, firm_orgnumber, out)),
        Value::Object(map) => {
            if let Some(data) = map.get("data") {
                return collect_parties(data, firm_orgnumber, out);
            }
            let org = map.get("organizationNumber").and_then(Value::as_str);
            if org != Some(firm_orgnumber)
                && map.get("isDeleted") != Some(&Value::Bool(true))
                && let Some(org) = org
                && regnmed_core::orgnumber::is_valid(org)
            {
                out.push(org.to_string());
            }
        }
        _ => {}
    }
}

/// Every resource in [`RESOURCES`], in the shape Altinn's requests take.
fn rights() -> Vec<Value> {
    RESOURCES
        .iter()
        .map(|r| json!({ "resource": [{ "id": "urn:altinn:resource", "value": r }] }))
        .collect()
}

fn is_unknown_request(status: reqwest::StatusCode, text: &str) -> bool {
    status == reqwest::StatusCode::NOT_FOUND
        || serde_json::from_str::<Value>(text).is_ok_and(|e| e["code"] == UNKNOWN_REQUEST)
}

fn parse_request(text: &str) -> Result<SystemUserRequest> {
    let request: SystemUserRequest =
        serde_json::from_str(text).context("reading Altinn's system user request")?;
    if let Some(url) = &request.confirm_url {
        anyhow::ensure!(
            is_altinn_url(url),
            "Altinn returned an unexpected approval link"
        );
    }
    Ok(request)
}

/// The link is shown to a company admin, so only Altinn's own hosts pass.
fn is_altinn_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str().is_some_and(|host| {
                let host = host.to_ascii_lowercase();
                host == "altinn.no" || host.ends_with(".altinn.no")
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_altinn_can_supply_the_approval_link() {
        assert!(is_altinn_url(
            "https://authn.ui.tt02.altinn.no/authfront/ui/x"
        ));
        for url in [
            "http://authn.altinn.no/x",
            "https://altinn.no.evil.example/x",
            "https://evilaltinn.no/x",
            "javascript:alert(1)",
        ] {
            assert!(!is_altinn_url(url), "{url}");
        }
    }

    #[test]
    fn the_firm_subunits_and_deleted_parties_are_not_clients() {
        let body = json!({"links": {"next": null}, "data": [[
            {"organizationNumber": "935115086", "type": "Organization",
             "subunits": [{"organizationNumber": "974760673"}]},
            {"organizationNumber": "311032240", "isDeleted": false,
             "subunits": [{"organizationNumber": "314752538"}]},
            {"organizationNumber": "889640782", "isDeleted": true},
            {"type": "Person", "name": "Kari"},
        ]]});
        let mut out = Vec::new();
        collect_parties(&body, "935115086", &mut out);
        // 314752538 is 311032240's underenhet: one client, not two
        // (seen as a second row in «Sjekk i Altinn» in TT02 2026-12-18).
        assert_eq!(out, ["311032240"]);
    }

    #[test]
    fn the_next_page_stays_on_altinn() {
        let lister = ClientsLister::new("https://platform.tt02.altinn.no");
        assert_eq!(
            lister.next_page("/accessmanagement/x?page=2").unwrap(),
            "https://platform.tt02.altinn.no/accessmanagement/x?page=2"
        );
        assert!(
            lister
                .next_page("https://platform.tt02.altinn.no/accessmanagement/x?page=2")
                .is_ok()
        );
        for foreign in [
            "https://evil.example/x",
            "//evil.example/x",
            "https://platform.tt02.altinn.no.evil.example/x",
        ] {
            assert!(lister.next_page(foreign).is_err(), "{foreign}");
        }
    }

    #[test]
    fn a_request_with_a_foreign_link_is_refused() {
        let body = r#"{"id":"1","status":"New","confirmUrl":"https://evil.example/x"}"#;
        assert!(parse_request(body).is_err());
        let ok = r#"{"id":"1","status":"New","confirmUrl":"https://authn.ui.tt02.altinn.no/a"}"#;
        assert_eq!(parse_request(ok).unwrap().status, "New");
    }

    /// The shape TT02 answered a change request with on 2026-12-03.
    #[test]
    fn a_change_request_reads_its_required_rights() {
        let body = r#"{"id":"b2627011-10cc-44ae-8ab1-f335ddf00135",
            "systemUserId":"f6fe9ef1-63a2-467d-a363-bb8334f82104","status":"New",
            "requiredRights":[{"resource":[{"id":"urn:altinn:resource","value":"ske-kontroll"}]}],
            "unwantedRights":[],
            "confirmUrl":"https://am.ui.tt02.altinn.no/accessmanagement/ui/systemuser/changerequest?id=b2627011-10cc-44ae-8ab1-f335ddf00135&DONTCHOOSEREPORTEE=true"}"#;
        let change = parse_request(body).unwrap();
        assert_eq!(change.resources(), Some(vec!["ske-kontroll"]));
        assert!(change.confirm_url.is_some());
    }

    #[test]
    fn a_request_for_fewer_rights_is_not_current() {
        let request = |resources: &[&str]| SystemUserRequest {
            id: "r".into(),
            status: "New".into(),
            confirm_url: None,
            rights: Some(
                resources
                    .iter()
                    .map(|r| json!({ "resource": [{ "id": "urn:altinn:resource", "value": r }] }))
                    .collect(),
            ),
        };
        let mut reversed = RESOURCES.to_vec();
        reversed.reverse();
        assert!(request(&reversed).asks_for_current_rights());
        assert!(!request(&RESOURCES[..3]).asks_for_current_rights());
        assert!(!request(&[RESOURCES.as_slice(), &["extra"]].concat()).asks_for_current_rights());
        let unknown = SystemUserRequest {
            rights: None,
            ..request(&[])
        };
        assert!(unknown.asks_for_current_rights());
        let unreadable = SystemUserRequest {
            rights: Some(vec![json!({ "Resource": "ske-kontroll" })]),
            ..request(&[])
        };
        assert!(unreadable.asks_for_current_rights());
    }

    /// The request and the registered system must name the same resources:
    /// a right the system lacks gets the request refused, and one the request
    /// lacks leaves the customer without it.
    #[test]
    fn the_request_asks_for_every_right_the_system_has() {
        let script = include_str!("../../../scripts/altinn-system.py");
        let rights = script
            .split_once("\"rights\": [")
            .and_then(|(_, rest)| rest.split_once("for r in ("))
            .and_then(|(_, rest)| rest.split_once("\n        )"))
            .expect("the rights block in scripts/altinn-system.py")
            .0;
        let mut registered: Vec<&str> = rights
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with('"'))
            .map(|line| line.trim_end_matches(',').trim_matches('"'))
            .collect();
        let mut requested = RESOURCES.to_vec();
        registered.sort_unstable();
        requested.sort_unstable();
        assert_eq!(requested, registered);
    }
}
