//! An Altinn 3 app, reached with a person's ID-porten token exchanged for
//! an Altinn token. The mva-melding (`vat_return`) and the årsregnskap
//! (`annual_accounts`) are two apps on this one client: create an
//! instance, put its data, move its process, read it back.
//!
//! Every call answers with [`FilingError`], which keeps apart the two
//! failures that permit different things next: a refusal, where nothing
//! moved, and no clear answer, where the call may have taken effect.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(60);

/// A call that hangs would hold the worker's slot and the filing's lock.
pub(crate) fn filing_http() -> reqwest::Client {
    http_with(CONNECT_TIMEOUT, TOTAL_TIMEOUT)
}

pub(crate) fn http_with(connect: Duration, total: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(connect)
        .timeout(total)
        .build()
        .expect("a TLS backend")
}

/// Why a failed call failed, because the two answers permit different things.
#[derive(Debug)]
pub enum FilingError {
    /// Altinn answered and refused: nothing moved.
    Refused { status: u16, body: String },
    /// No clear answer: the call may or may not have taken effect.
    Unresolved(String),
}

impl std::fmt::Display for FilingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused { status, body } => write!(f, "Altinn refused ({status}): {body}"),
            Self::Unresolved(e) => write!(f, "no clear answer from Altinn: {e}"),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    pub id: String,
    #[serde(default)]
    pub data: Vec<DataElement>,
    pub process: Option<InstanceProcess>,
    #[serde(default)]
    pub status: Option<InstanceStatus>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InstanceStatus {
    #[serde(default)]
    pub substatus: Option<Substatus>,
}

/// What the receiving service says about the instance, apart from the
/// process: Skatteetaten sets it once it has handled a submission.
#[derive(Debug, Clone, Deserialize)]
pub struct Substatus {
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataElement {
    pub id: String,
    pub data_type: String,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceProcess {
    pub current_task: Option<InstanceTask>,
    #[serde(default)]
    pub ended: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceTask {
    pub element_id: String,
    #[serde(default)]
    pub name: Option<String>,
}

impl Instance {
    pub fn task(&self) -> Option<&str> {
        self.process
            .as_ref()?
            .current_task
            .as_ref()
            .map(|t| t.element_id.as_str())
    }
    /// The process has run to its end event.
    pub fn has_ended(&self) -> bool {
        self.process
            .as_ref()
            .is_some_and(|p| p.current_task.is_none() && p.ended.is_some())
    }
    pub fn substatus(&self) -> Option<&str> {
        self.status.as_ref()?.substatus.as_ref()?.label.as_deref()
    }
    pub fn element(&self, data_type: &str) -> Option<&DataElement> {
        self.data.iter().find(|d| d.data_type == data_type)
    }
}

/// Only the name: the profile also carries the national ID, which the parser
/// drops. A parse error is not echoed, since it can quote the body.
fn profile_name(body: &str) -> Result<String, FilingError> {
    #[derive(Deserialize)]
    struct Profile {
        party: Party,
    }
    #[derive(Deserialize)]
    struct Party {
        name: String,
        person: Option<Person>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Person {
        first_name: Option<String>,
        middle_name: Option<String>,
        last_name: Option<String>,
    }
    let unreadable = || FilingError::Unresolved("unreadable Altinn user profile".into());
    let profile: Profile = serde_json::from_str(body).map_err(|_| unreadable())?;
    // `party.name` is surname first; Skatteetaten's receipt is given name first.
    let given_name_first = profile.party.person.as_ref().and_then(|person| {
        let [first, middle, last] = [&person.first_name, &person.middle_name, &person.last_name]
            .map(|part| part.as_deref().unwrap_or("").trim());
        (!first.is_empty() && !last.is_empty()).then(|| {
            [first, middle, last]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
    });
    let name = given_name_first.unwrap_or_else(|| profile.party.name.trim().to_string());
    if name.is_empty() {
        return Err(unreadable());
    }
    Ok(name)
}

/// What the app's own validation objects to: the texts of the issues with
/// severity Error (1). Warnings and information do not stop the process.
fn validation_errors(body: &str) -> Result<Vec<String>, FilingError> {
    let issues: Vec<serde_json::Value> = serde_json::from_str(body)
        .map_err(|e| FilingError::Unresolved(format!("unreadable validation answer: {e}")))?;
    Ok(issues
        .iter()
        .filter(|i| i["severity"] == 1)
        .map(|i| {
            ["description", "customTextKey", "code"]
                .iter()
                .find_map(|k| i[*k].as_str().filter(|s| !s.trim().is_empty()))
                .unwrap_or("ukjent feil")
                .to_string()
        })
        .collect())
}

const SCAN_PENDING: &str = "DataElementFileScanPending";
const SCAN_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
const SCAN_WAIT_ROUNDS: usize = 15;

/// True when the only thing stopping the instance is a file scan that has
/// not finished yet, read from each error's `code` (its description may be
/// any text). Any other error is real and is reported at once.
fn only_scan_pending(body: &str) -> bool {
    let issues: Vec<serde_json::Value> = serde_json::from_str(body).unwrap_or_default();
    let errors: Vec<_> = issues.iter().filter(|i| i["severity"] == 1).collect();
    !errors.is_empty() && errors.iter().all(|i| i["code"] == SCAN_PENDING)
}

/// One Altinn app, reached with the person's exchanged token.
/// Whom an instance is created for: a company, or a person filing their
/// own form (an enkeltpersonforetak's owner).
#[derive(Clone, Copy)]
pub enum Owner<'a> {
    Organisation(&'a str),
    Person(&'a str),
}

pub struct AppClient {
    /// `https://platform.tt02.altinn.no` in test.
    pub platform_url: String,
    /// `https://{org}.apps.tt02.altinn.no/{org}/{app}/instances` in test.
    pub instances_url: String,
    pub(crate) http: reqwest::Client,
}

impl AppClient {
    pub fn new(platform_url: impl Into<String>, instances_url: impl Into<String>) -> Self {
        Self {
            platform_url: platform_url.into().trim_end_matches('/').to_string(),
            instances_url: instances_url.into().trim_end_matches('/').to_string(),
            http: filing_http(),
        }
    }

    pub fn instance_url(&self, instance_id: &str) -> String {
        format!("{}/{instance_id}", self.instances_url)
    }

    pub async fn altinn_token(&self, idporten_token: &str) -> Result<String, FilingError> {
        let response = self
            .http
            .get(format!(
                "{}/authentication/api/v1/exchange/id-porten",
                self.platform_url
            ))
            .bearer_auth(idporten_token)
            .send()
            .await
            .map_err(unresolved)?;
        // The token comes back as a bare JWT, sometimes JSON-quoted.
        Ok(read(response).await?.trim().trim_matches('"').to_string())
    }

    /// The name Altinn holds for the person the token belongs to. ID-porten
    /// gives a name only for some eIDs, so this is the source for all of them.
    pub async fn signer_name(&self, token: &str) -> Result<String, FilingError> {
        let app = self
            .instances_url
            .strip_suffix("/instances")
            .unwrap_or(&self.instances_url);
        let response = self
            .http
            .get(format!("{app}/api/v1/profile/user"))
            .bearer_auth(token)
            .header("accept", "application/json")
            .send()
            .await
            .map_err(unresolved)?;
        let status = response.status();
        // Status only: this endpoint's body is about a person.
        if !status.is_success() {
            return Err(FilingError::Unresolved(format!(
                "Altinn user profile answered {status}"
            )));
        }
        profile_name(&response.text().await.map_err(unresolved)?)
    }

    pub async fn create_instance(
        &self,
        token: &str,
        orgnumber: &str,
    ) -> Result<Instance, FilingError> {
        self.create_instance_with(token, Owner::Organisation(orgnumber), None)
            .await
    }

    /// With `dataValues`, which some apps read at creation, such as the
    /// skattemelding's `inntektsaar`.
    pub async fn create_instance_with(
        &self,
        token: &str,
        owner: Owner<'_>,
        data_values: Option<serde_json::Value>,
    ) -> Result<Instance, FilingError> {
        let mut body = serde_json::json!({
            "instanceOwner": match owner {
                Owner::Organisation(orgnumber) => serde_json::json!({ "organisationNumber": orgnumber }),
                Owner::Person(national_id) => serde_json::json!({ "personNumber": national_id }),
            }
        });
        if let Some(values) = data_values {
            body["dataValues"] = values;
        }
        let response = self
            .http
            .post(&self.instances_url)
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .map_err(unresolved)?;
        parse_instance(read(response).await?)
    }

    pub async fn instance(&self, token: &str, url: &str) -> Result<Instance, FilingError> {
        Ok(self.instance_raw(token, url).await?.0)
    }

    /// The instance and Altinn's own JSON of it, kept as the record.
    pub async fn instance_raw(
        &self,
        token: &str,
        url: &str,
    ) -> Result<(Instance, String), FilingError> {
        let response = self
            .http
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(unresolved)?;
        let body = read(response).await?;
        Ok((parse_instance(body.clone())?, body))
    }

    /// Replaces the content of an existing data element. Doing it twice
    /// leaves the same content, so a retry is safe.
    pub async fn put_data(
        &self,
        token: &str,
        instance_url: &str,
        element_id: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<(), FilingError> {
        let response = self
            .http
            .put(format!("{instance_url}/data/{element_id}"))
            .bearer_auth(token)
            .header("content-type", content_type)
            .body(body)
            .send()
            .await
            .map_err(unresolved)?;
        read(response).await.map(drop)
    }

    /// Adds a data element. Doing it twice adds two, so a caller retries
    /// only after reading the instance back.
    pub async fn post_data(
        &self,
        token: &str,
        instance_url: &str,
        data_type: &str,
        content_type: &str,
        filename: &str,
        body: Vec<u8>,
    ) -> Result<(), FilingError> {
        let response = self
            .http
            .post(format!("{instance_url}/data?dataType={data_type}"))
            .bearer_auth(token)
            .header("content-type", content_type)
            .header(
                "content-disposition",
                format!("attachment; filename={filename}"),
            )
            .body(body)
            .send()
            .await
            .map_err(unresolved)?;
        read(response).await.map(drop)
    }

    /// The app's own validation of the instance as it stands, read-only.
    /// An attachment Altinn is still virus-scanning shows up as an error
    /// (`DataElementFileScanPending`, TT02 2026-12-05) that clears by
    /// itself, so it is waited out rather than reported as an avvik.
    pub async fn validate(
        &self,
        token: &str,
        instance_url: &str,
    ) -> Result<Vec<String>, FilingError> {
        for round in 1..=SCAN_WAIT_ROUNDS {
            let response = self
                .http
                .get(format!("{instance_url}/validate"))
                .bearer_auth(token)
                .header("accept", "application/json")
                .send()
                .await
                .map_err(unresolved)?;
            let body = read(response).await?;
            if !only_scan_pending(&body) {
                return validation_errors(&body);
            }
            if round < SCAN_WAIT_ROUNDS {
                tokio::time::sleep(SCAN_WAIT).await;
            }
        }
        Err(FilingError::Unresolved(
            "Altinn is still virus-scanning an uploaded file".into(),
        ))
    }

    pub async fn process_next(&self, token: &str, instance_url: &str) -> Result<(), FilingError> {
        let response = self
            .http
            .put(format!("{instance_url}/process/next"))
            .bearer_auth(token)
            .header("content-type", "application/json")
            .send()
            .await
            .map_err(unresolved)?;
        read(response).await.map(drop)
    }

    /// Moves the process on with one of the task's actions, as the app's
    /// own buttons do (`confirm`, `sign`).
    pub async fn process_action(
        &self,
        token: &str,
        instance_url: &str,
        action: &str,
    ) -> Result<(), FilingError> {
        let response = self
            .http
            .put(format!("{instance_url}/process/next"))
            .bearer_auth(token)
            .json(&serde_json::json!({ "action": action }))
            .send()
            .await
            .map_err(unresolved)?;
        read(response).await.map(drop)
    }

    /// Removes a draft that will never be confirmed.
    pub async fn delete_instance(&self, token: &str, url: &str) -> Result<(), FilingError> {
        let response = self
            .http
            .delete(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(unresolved)?;
        read(response).await.map(drop)
    }

    /// The bytes of one data element and their content type.
    pub async fn document(
        &self,
        token: &str,
        instance_url: &str,
        element: &DataElement,
    ) -> Result<(Vec<u8>, String), FilingError> {
        let response = self
            .http
            .get(format!("{instance_url}/data/{}", element.id))
            .bearer_auth(token)
            .send()
            .await
            .map_err(unresolved)?;
        let status = response.status();
        if !status.is_success() {
            return Err(refused(
                status.as_u16(),
                response.text().await.unwrap_or_default(),
            ));
        }
        let content_type = element
            .content_type
            .clone()
            .unwrap_or_else(|| "application/octet-stream".into());
        let bytes = response.bytes().await.map_err(unresolved)?;
        Ok((bytes.to_vec(), content_type))
    }
}

pub(crate) fn unresolved(e: reqwest::Error) -> FilingError {
    // Without the URL: an error text must never carry more than it needs.
    FilingError::Unresolved(e.without_url().to_string())
}

pub(crate) fn refused(status: u16, body: String) -> FilingError {
    let body = body.chars().take(2000).collect();
    // A 408 is a timeout, so it says nothing about whether the call took effect.
    if status >= 500 || status == 408 {
        FilingError::Unresolved(format!("{status}: {body}"))
    } else {
        FilingError::Refused { status, body }
    }
}

pub(crate) async fn read(response: reqwest::Response) -> Result<String, FilingError> {
    let status = response.status();
    let body = response.text().await.map_err(unresolved)?;
    if status.is_success() {
        Ok(body)
    } else {
        Err(refused(status.as_u16(), body))
    }
}

fn parse_instance(body: String) -> Result<Instance, FilingError> {
    serde_json::from_str(&body)
        .map_err(|e| FilingError::Unresolved(format!("unreadable instance: {e}")))
}

/// When a JWT expires, read without verifying it: we hold it as issued
/// and only need to know when to stop trying it.
pub fn token_expiry(token: &str) -> Option<DateTime<Utc>> {
    #[derive(Deserialize)]
    struct Claims {
        exp: i64,
    }
    let claims: Claims = jsonwebtoken::dangerous::insecure_decode_claims(token).ok()?;
    DateTime::from_timestamp(claims.exp, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_expiry_is_read_from_any_token_that_has_one() {
        use base64::Engine;
        let token = |claims: &str| {
            let part = |p: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(p);
            format!("{}.{}.c2ln", part(r#"{"alg":"RS256"}"#), part(claims))
        };
        // Long expired, with an audience: still read, never judged.
        assert_eq!(
            token_expiry(&token(r#"{"exp":1700000000,"aud":"x"}"#)),
            DateTime::from_timestamp(1_700_000_000, 0)
        );
        assert_eq!(token_expiry(&token(r#"{"aud":"x"}"#)), None);
        assert_eq!(token_expiry("not a token"), None);
    }

    #[test]
    fn a_profile_yields_the_name_and_never_the_national_id() {
        let name = profile_name(
            r#"{"userId": 1, "party": {"name": " VERD DIODE ", "ssn": "01010112345"}}"#,
        )
        .unwrap();
        assert_eq!(name, "VERD DIODE");
        for body in [
            r#"{"party": {"name": " "}}"#,
            r#"{"party": {"ssn": "01010112345"}}"#,
        ] {
            let error = profile_name(body).unwrap_err().to_string();
            assert!(!error.contains("01010112345"), "{error}");
        }
    }

    #[test]
    fn a_profile_name_is_given_name_first() {
        let name = |person: &str| {
            profile_name(&format!(
                r#"{{"party": {{"name": "METODE HEL", "ssn": "01010112345", "person": {person}}}}}"#
            ))
            .unwrap()
        };
        // The shape TT02 answered on 2026-11-23.
        assert_eq!(
            name(r#"{"firstName": "HEL", "middleName": "", "lastName": "METODE"}"#),
            "HEL METODE"
        );
        assert_eq!(
            name(r#"{"firstName": " HEL ", "middleName": "VED", "lastName": "METODE"}"#),
            "HEL VED METODE"
        );
        // Without both names, Altinn's own display name is all there is.
        for person in [
            "null",
            "{}",
            r#"{"firstName": "HEL", "lastName": " "}"#,
            r#"{"firstName": null, "lastName": "METODE"}"#,
        ] {
            assert_eq!(name(person), "METODE HEL");
        }
    }

    #[test]
    fn a_server_error_is_never_read_as_a_refusal() {
        assert!(matches!(
            refused(502, "x".into()),
            FilingError::Unresolved(_)
        ));
        assert!(matches!(
            refused(408, "x".into()),
            FilingError::Unresolved(_)
        ));
        assert!(matches!(
            refused(403, "x".into()),
            FilingError::Refused { status: 403, .. }
        ));
    }

    #[test]
    fn only_errors_stop_the_process() {
        // The shape Altinn's app-lib v8 answers on /validate.
        let body = r#"[
            {"severity": 1, "code": "required", "description": "Feltet må fylles ut", "field": "x"},
            {"severity": 2, "description": "Bare en advarsel"},
            {"severity": 1, "customTextKey": "noteMaskinellBehnadling.message02", "description": null},
            {"severity": 1}
        ]"#;
        assert_eq!(
            validation_errors(body).unwrap(),
            [
                "Feltet må fylles ut",
                "noteMaskinellBehnadling.message02",
                "ukjent feil"
            ]
        );
        assert!(validation_errors("[]").unwrap().is_empty());
        // A file still being scanned is waited out; anything beside it is not.
        assert!(only_scan_pending(
            r#"[{"severity": 1, "code": "DataElementFileScanPending", "description": "Filen skannes"},
                {"severity": 2, "description": "Bare en advarsel"}]"#
        ));
        assert!(!only_scan_pending("[]"));
        assert!(!only_scan_pending(
            r#"[{"severity": 1, "code": "DataElementFileScanPending"},
                {"severity": 1, "code": "required", "description": "Feltet må fylles ut"}]"#
        ));
        assert!(!only_scan_pending("<html/>"));
        assert!(
            validation_errors("<html/>").is_err(),
            "unreadable is not clean"
        );
    }

    #[test]
    fn only_a_process_at_its_end_has_ended() {
        let instance = |process: serde_json::Value| -> Instance {
            serde_json::from_value(serde_json::json!({ "id": "1/g", "process": process })).unwrap()
        };
        assert!(
            instance(serde_json::json!({ "currentTask": null, "ended": "2027-05-01T10:00:00Z" }))
                .has_ended()
        );
        assert!(
            !instance(serde_json::json!({ "currentTask": { "elementId": "Signering" } }))
                .has_ended()
        );
        assert!(!instance(serde_json::json!({ "currentTask": null })).has_ended());
        assert!(!instance(serde_json::Value::Null).has_ended());
    }
}
