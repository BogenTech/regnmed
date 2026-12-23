//! Årsregnskap til Regnskapsregisteret (#12, docs/aarsregnskap.md): the
//! RR-0002 underskjema built from the ledger, as a preview and as the XML
//! file, and «Godkjenn og send» through Brønnøysundregistrenes Altinn app.
//!
//! - GET  /companies/{id}/reports/arsregnskap?year=           → JSON preview
//! - GET  /companies/{id}/reports/arsregnskap?year=&format=xml[&aarsverk=]
//!   → the underskjema as XML, for filing by hand; needs no approval
//! - GET  /companies/{id}/reports/arsregnskap/noter?year=[&format=pdf]
//!   → the notes drafted from the ledger, and the saved ones
//! - PUT  /companies/{id}/reports/arsregnskap/noter           save them
//! - GET  /companies/{id}/annual-accounts-filings?year=
//! - POST /companies/{id}/annual-accounts-filings             store it, start the sign-in
//! - GET  /companies/{id}/annual-accounts-filings/{fid}
//! - POST /companies/{id}/annual-accounts-filings/{fid}/authorize
//! - POST /companies/{id}/annual-accounts-filings/{fid}/approve
//! - POST /companies/{id}/annual-accounts-filings/{fid}/abandon
//! - POST /companies/{id}/annual-accounts-filings/{fid}/close-unresolved
//! - GET  /companies/{id}/annual-accounts-filings/{fid}/files/{name}
//!
//! The sign-in is the mva-melding's (`vat_filing`): one ID-porten login per
//! filing, finished only by the person who started it, and that person's
//! token signs the form in Altinn.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{Duration, NaiveDate, Utc};
use regnmed_core::annual_accounts::MainForm;
use regnmed_core::annual_notes::{self, Note};
use regnmed_core::hash::sha256;
use regnmed_core::secret::seal;
use regnmed_db::annual_accounts_filing::{
    self as filings, ApprovalOutcome, Approver, Event, Filing, Prepared, SentFile,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::herding::{Vis, file_response, safe_content_type};
use crate::vat_filing::{LOGIN_MINUTES, PendingLogin, name, random};
use crate::{AppState, IdportenRail};

/// Each PDF at most this large, well inside Altinn's 30 MB and the API's
/// request limit once base64-encoded.
const MAX_PDF_BYTES: usize = 6 * 1024 * 1024;

#[derive(Deserialize)]
pub struct AnnualAccountsQuery {
    year: Option<i32>,
    format: Option<String>,
    /// Gjennomsnittlig antall årsverk, the note a small company gives in
    /// the form itself.
    #[serde(rename = "aarsverk")]
    employees_fte: Option<String>,
}

/// The form's four parts, for the preview's headings.
fn part(path: &str) -> &'static str {
    if path.contains("/overfoeringer/") {
        "Disponering"
    } else if path.starts_with("resultatregnskap") {
        "Resultatregnskap"
    } else if path.starts_with("balanseAnleggsmidlerOmloepsmidler") {
        "Eiendeler"
    } else {
        "Egenkapital og gjeld"
    }
}

fn period_end(year: i32) -> Result<NaiveDate, ApiError> {
    regnmed_core::fiscal_year::period(year)
        .map(|(_, end)| end)
        .ok_or_else(|| ApiError::BadRequest("invalid year".into()))
}

/// What stops filing from regnmed, independent of the figures: the rail is
/// off, or `noteMaskinellBehandling` has no answer from Brønnøysund yet.
fn filing_obstacle(state: &AppState) -> Option<&'static str> {
    match state
        .idporten
        .as_ref()
        .and_then(|r| r.annual_accounts.as_ref())
    {
        None => Some("Innsending av årsregnskap fra regnmed er ikke slått på."),
        Some(rail) if rail.machine_note_code.is_none() => Some(
            "Innsending fra regnmed venter på at Brønnøysundregistrene forklarer feltet \
             noteMaskinellBehandling, som skjemaet krever. Til da sender du årsregnskapet i Altinn.",
        ),
        Some(_) => None,
    }
}

pub async fn annual_accounts(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<AnnualAccountsQuery>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let today = Utc::now().date_naive();
    let y = query
        .year
        .unwrap_or_else(|| regnmed_core::fiscal_year::of(today) - 1);
    period_end(y)?;
    let employees_fte = query
        .employees_fte
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let form = filings::sub_form(&state.pool, company_id, y, today, employees_fte).await?;

    if query.format.as_deref() == Some("xml") {
        let xml =
            regnmed_core::annual_accounts::render_sub_form(&form).map_err(ApiError::BadRequest)?;
        return Ok(file_response(
            Vis::Attachment,
            &format!("arsregnskap-{y}-underskjema.xml"),
            "application/xml",
            xml,
        ));
    }

    let rows: Vec<_> = form
        .rows()
        .map(|l| {
            json!({
                "linje": l.key,
                "del": part(l.path),
                "ledetekst": l.label,
                "sum": l.sum,
                "ar_kr": form.this_year.get(l.key),
                "fjor_kr": form.last_year.as_ref().map(|ly| ly.get(l.key)),
            })
        })
        .collect();
    let obstacles = form.obstacles();
    let filing_obstacle = filing_obstacle(&state);
    Ok(Json(json!({
        "ar": y,
        // rskl. § 8-2 and § 8-3: sent within a month of adoption, and the
        // late-filing fee runs from 1 August the year after.
        "frist": format!("{}-07-31", y + 1),
        "linjer": rows,
        "har_fjorar": form.last_year.is_some(),
        "avrunding_kr": form.this_year.rounding_kr,
        "hindringer": obstacles,
        "innsending_mulig": filing_obstacle.is_none() && obstacles.is_empty(),
        "innsending": filing_obstacle,
    }))
    .into_response())
}

fn notes_json<'a>(notes: impl IntoIterator<Item = &'a Note>) -> Value {
    notes
        .into_iter()
        .map(|n| json!({ "tittel": n.title, "tekst": n.text }))
        .collect()
}

async fn notes_pdf(
    state: &AppState,
    company_id: Uuid,
    year: i32,
    notes: &[Note],
) -> Result<Vec<u8>, ApiError> {
    let company = regnmed_db::settings::company_settings(&state.pool, company_id).await?;
    Ok(annual_notes::render_pdf(
        &company.name,
        &company.orgnumber,
        year,
        notes,
    ))
}

#[derive(Deserialize)]
pub struct NotesQuery {
    year: i32,
    format: Option<String>,
}

pub async fn notes(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<NotesQuery>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    period_end(query.year)?;
    let found = regnmed_db::annual_notes::load(&state.pool, company_id, query.year).await?;
    if query.format.as_deref() == Some("pdf") {
        let saved = found.saved.ok_or_else(|| {
            ApiError::BadRequest(format!("Notene for {} er ikke lagret.", query.year))
        })?;
        return Ok(file_response(
            Vis::Attachment,
            &format!("noter-{}.pdf", query.year),
            "application/pdf",
            notes_pdf(&state, company_id, query.year, &saved.notes).await?,
        ));
    }
    Ok(Json(json!({
        "forslag": notes_json(&found.suggested),
        "valgfrie": found.optional.iter().map(|o| json!({
            "sporsmal": o.question,
            "tittel": o.note.title,
            "tekst": o.note.text,
        })).collect::<Vec<_>>(),
        "lagret": found.saved.as_ref().map(|s| json!({
            "noter": notes_json(&s.notes),
            "av": s.saved_by,
            "tidspunkt": s.saved_at.to_rfc3339(),
            "mangler": annual_notes::incomplete(&s.notes),
            "endret_siden": s.outdated,
        })),
    }))
    .into_response())
}

#[derive(Deserialize)]
pub struct NoteLine {
    #[serde(rename = "tittel")]
    title: String,
    #[serde(rename = "tekst")]
    text: String,
}

#[derive(Deserialize)]
pub struct SaveNotesRequest {
    year: i32,
    #[serde(rename = "noter")]
    notes: Vec<NoteLine>,
    /// `forslag` as the page showed it while the notes were written.
    #[serde(rename = "forslag")]
    shown: Vec<NoteLine>,
}

/// Blanks may stay in a draft; filing refuses them.
pub async fn save_notes(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<SaveNotesRequest>,
) -> Result<StatusCode, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::AnnualAccountsSubmit,
    )
    .await?;
    period_end(request.year)?;
    let notes: Vec<Note> = request
        .notes
        .into_iter()
        .map(|n| Note {
            title: n.title.trim().into(),
            text: n.text.replace('\r', "").trim().into(),
        })
        .collect();
    annual_notes::check(&notes).map_err(ApiError::BadRequest)?;
    let shown: Vec<Note> = request
        .shown
        .into_iter()
        .map(|n| Note {
            title: n.title,
            text: n.text,
        })
        .collect();
    regnmed_db::annual_notes::save(
        &state.pool,
        company_id,
        request.year,
        &notes,
        &shown,
        name(&person),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The saved notes as the PDF to file, or why they are not ready.
async fn saved_notes_pdf(
    state: &AppState,
    company_id: Uuid,
    year: i32,
) -> Result<Vec<u8>, ApiError> {
    let saved = regnmed_db::annual_notes::load(&state.pool, company_id, year)
        .await?
        .saved
        .ok_or_else(|| {
            ApiError::BadRequest(
                "Årsregnskapet må ha noter. Lagre notene, eller legg ved en PDF.".into(),
            )
        })?;
    let blanks = annual_notes::incomplete(&saved.notes);
    if !blanks.is_empty() {
        return Err(ApiError::BadRequest(format!(
            "Disse notene er ikke fylt ut: {}.",
            blanks.join(", ")
        )));
    }
    if !saved.outdated.is_empty() {
        return Err(ApiError::BadRequest(format!(
            "Regnskapet er endret etter at notene ble lagret. Se over og lagre dem på nytt: {}.",
            saved.outdated.join(", ")
        )));
    }
    notes_pdf(state, company_id, year, &saved.notes).await
}

fn rail(state: &AppState) -> Result<(&IdportenRail, &filings::Rail), ApiError> {
    let off = || ApiError::BadRequest(filing_obstacle(state).unwrap_or_default().into());
    let idporten = state.idporten.as_deref().ok_or_else(off)?;
    let rail = idporten.annual_accounts.as_deref().ok_or_else(off)?;
    Ok((idporten, rail))
}

async fn correction_refused(
    state: &AppState,
    filing: &Filing,
    events: &[Event],
) -> Result<Option<String>, ApiError> {
    // With the rail off nothing can be signed, so there is nothing to refuse.
    let Ok((_, rail)) = rail(state) else {
        return Ok(None);
    };
    let today = (rail.today)();
    Ok(filings::correction_refused(&state.pool, filing, events, today).await?)
}

async fn view(state: &AppState, filing: &Filing, events: &[Event]) -> Result<Value, ApiError> {
    let refused = correction_refused(state, filing, events).await?;
    let open_job = filings::job_open(&state.pool, filing.company_id, filing.id).await?;
    let status = filings::status(events);
    let approved = filings::approved_by(events);
    let problem = events
        .iter()
        .rev()
        .find(|e| e.detail.get("melding").is_some() || e.detail.get("avvik").is_some())
        .filter(|e| e.kind == status);
    let signed = events.iter().find(|e| e.kind == "signert");
    Ok(json!({
        "id": filing.id,
        "year": filing.year,
        "status": status,
        "aarsverk": filing.employees_fte,
        "levert": filings::delivered(events),
        "korrigerer": regnmed_db::vat_filing::corrects(events),
        "requested_by": filing.requested_by,
        "created_at": filing.created_at.to_rfc3339(),
        "godkjent_av": approved.and_then(|e| e.detail["name"].as_str()),
        "godkjent_at": approved.map(|e| e.created_at.to_rfc3339()),
        "signert_at": signed.map(|e| e.created_at.to_rfc3339()),
        "mangler": signed.map(|e| e.detail["mangler"].clone()),
        "signatur_sha256": signed.and_then(|e| e.detail["signatur_sha256"].as_str()),
        "melding": problem.and_then(|e| e.detail["melding"].as_str()),
        "avvik": problem.and_then(|e| e.detail.get("avvik")).cloned().unwrap_or(json!([])),
        "mangler_altinn_rett": problem.is_some_and(|e| e.detail["mangler_altinn_rett"] == true),
        "filer": filings::files(&state.pool, filing.id).await?,
        "jobb_aktiv": open_job,
        "kan_godkjennes": filings::can_authorize(events, open_job) && refused.is_none(),
        // Why a stored correction can no longer be signed.
        "korrigering_stengt": refused,
        "kan_avbrytes": filings::can_abandon(events, open_job),
        "kan_lukkes": filings::can_close_unresolved(events, open_job),
        "kan_vaere_sendt": filings::may_have_reached_altinn(events),
        "lukking": filings::closing(events).map(|e| json!({
            "funn": e.detail["funn"],
            "notat": e.detail["notat"],
            "av": e.detail["name"],
            "tidspunkt": e.created_at.to_rfc3339(),
        })),
    }))
}

async fn load(
    state: &AppState,
    company_id: Uuid,
    id: Uuid,
) -> Result<(Filing, Vec<Event>), ApiError> {
    let filing = filings::get(&state.pool, company_id, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let events = filings::events(&state.pool, filing.id).await?;
    Ok((filing, events))
}

/// Starts a sign-in. `state` carries the company and filing, and names the
/// form so the portal returns to the årsregnskap rather than the mva-melding:
/// both come back through the one redirect registered at ID-porten.
async fn begin_login(
    state: &AppState,
    rail: &IdportenRail,
    filing: &Filing,
    person_id: Uuid,
) -> Result<String, ApiError> {
    let login_state = format!(
        "{}.{}.{}.arsregnskap",
        filing.company_id,
        filing.id,
        random()
    );
    let (pending, sealed) = PendingLogin::new(rail)?;
    filings::save_login(
        &state.pool,
        filing.id,
        person_id,
        &sha256(login_state.as_bytes()),
        &sealed,
        Utc::now() + Duration::minutes(LOGIN_MINUTES),
    )
    .await?;
    pending
        .authorize_url(
            rail,
            &login_state,
            regnmed_gov::idporten::ALTINN_APP_SCOPES,
            filing.id,
        )
        .await
}

#[derive(Deserialize)]
pub struct ListQuery {
    year: i32,
}

pub async fn list(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let mut out = Vec::new();
    for filing in filings::list(&state.pool, company_id, query.year).await? {
        let events = filings::events(&state.pool, filing.id).await?;
        out.push(view(&state, &filing, &events).await?);
    }
    Ok(Json(json!({
        "tilgjengelig": filing_obstacle(&state).is_none(),
        "hindring": filing_obstacle(&state),
        "filings": out,
    })))
}

pub async fn detail(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, filing_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let (filing, events) = load(&state, company_id, filing_id).await?;
    Ok(Json(view(&state, &filing, &events).await?))
}

/// What the person states about the company. None of it is derived: the
/// board adopts the accounts and the company knows its own audit choice.
#[derive(Deserialize)]
pub struct CreateRequest {
    year: i32,
    /// A new complete årsregnskap for a year already filed.
    #[serde(default, rename = "korriger")]
    correct: bool,
    #[serde(rename = "fastsatt_dato")]
    adopted_on: NaiveDate,
    #[serde(rename = "bekreftet_av")]
    confirmed_by: String,
    #[serde(rename = "smaa_foretak")]
    small_company: bool,
    #[serde(rename = "revisjon_valgt_bort")]
    audit_opted_out: bool,
    #[serde(rename = "autorisert_regnskapsforer")]
    prepared_by_authorized_accountant: bool,
    #[serde(rename = "aarsverk")]
    employees_fte: String,
    /// The company's own notes as a PDF, base64. Without it the notes saved
    /// in regnmed are filed.
    #[serde(rename = "noter_pdf", default)]
    notes_pdf: Option<String>,
    /// The auditor's report as a PDF, base64; only when audited.
    #[serde(rename = "revisjonsberetning_pdf", default)]
    audit_report_pdf: Option<String>,
}

fn pdf(base64: &str, what: &str) -> Result<Vec<u8>, ApiError> {
    let bytes = BASE64
        .decode(base64.trim())
        .map_err(|_| ApiError::BadRequest(format!("{what} kunne ikke leses.")))?;
    if !bytes.starts_with(b"%PDF-") {
        return Err(ApiError::BadRequest(format!("{what} må være en PDF.")));
    }
    if bytes.len() > MAX_PDF_BYTES {
        return Err(ApiError::BadRequest(format!(
            "{what} er større enn {} MB.",
            MAX_PDF_BYTES / 1024 / 1024
        )));
    }
    Ok(bytes)
}

/// The files to send, built from the ledger and the person's statements.
/// Every refusal says why; nothing is filled in on the company's behalf.
async fn build_files(
    state: &AppState,
    company_id: Uuid,
    machine_note_code: &str,
    r: &CreateRequest,
) -> Result<Vec<SentFile>, ApiError> {
    let end = period_end(r.year)?;
    let today = Utc::now().date_naive();
    if !r.small_company {
        return Err(ApiError::BadRequest(
            "Innsending fra regnmed er bygget for små foretak. Større foretak skal også sende \
             årsberetning og kontantstrømoppstilling, og må sende årsregnskapet i Altinn."
                .into(),
        ));
    }
    // shortcut: a day of slack instead of Europe/Oslo's date, since Norway
    // is ahead of UTC; add chrono-tz if a same-day rule ever needs it exact.
    if r.adopted_on > today + Duration::days(1) {
        return Err(ApiError::BadRequest(
            "Fastsettelsesdatoen kan ikke være fram i tid.".into(),
        ));
    }
    let fte = r.employees_fte.trim();
    if fte.is_empty() {
        return Err(ApiError::BadRequest(
            "Oppgi gjennomsnittlig antall årsverk. Små foretak gir den noten i skjemaet.".into(),
        ));
    }
    let notes = match &r.notes_pdf {
        Some(own) => pdf(own, "Notene")?,
        None => saved_notes_pdf(state, company_id, r.year).await?,
    };
    let audit_report = match (&r.audit_report_pdf, r.audit_opted_out) {
        (Some(b), false) => Some(pdf(b, "Revisjonsberetningen")?),
        (None, false) => {
            return Err(ApiError::BadRequest(
                "Et revidert årsregnskap sendes med revisjonsberetningen. Legg den ved som PDF."
                    .into(),
            ));
        }
        (Some(_), true) => {
            return Err(ApiError::BadRequest(
                "Revisjonen er valgt bort, så det er ingen revisjonsberetning å legge ved.".into(),
            ));
        }
        (None, true) => None,
    };
    let company = regnmed_db::settings::company_settings(&state.pool, company_id).await?;
    let org_form = company.org_form.unwrap_or_default();
    if org_form.trim() != "AS" {
        return Err(ApiError::BadRequest(format!(
            "Innsending fra regnmed er bygget for aksjeselskap (AS). Organisasjonsformen er «{}».",
            org_form.trim()
        )));
    }
    let form = filings::sub_form(&state.pool, company_id, r.year, today, Some(fte.into())).await?;
    let sub =
        regnmed_core::annual_accounts::render_sub_form(&form).map_err(ApiError::BadRequest)?;
    let (start, _) = regnmed_core::fiscal_year::period(r.year)
        .ok_or_else(|| ApiError::BadRequest("invalid year".into()))?;
    let main = regnmed_core::annual_accounts::render_main_form(&MainForm {
        orgnumber: company.orgnumber,
        org_form,
        name: company.name,
        year: r.year,
        period_start: start,
        period_end: end,
        adopted_on: r.adopted_on,
        confirmed_by: r.confirmed_by.clone(),
        small_company: r.small_company,
        audit_opted_out: r.audit_opted_out,
        prepared_by_authorized_accountant: r.prepared_by_authorized_accountant,
        machine_note_code: machine_note_code.into(),
        // Brønnøysund's template: «Systemnavn, versjon x», so a problem
        // they see can be traced to a release (images.yml sets the env).
        system_name: format!(
            "{}, versjon {}",
            filings::SYSTEM_NAME,
            option_env!("REGNMED_VERSION").unwrap_or("dev")
        ),
    })
    .map_err(ApiError::BadRequest)?;
    let mut files = vec![
        SentFile {
            name: "hovedskjema",
            content_type: "application/xml",
            content: main.into_bytes(),
        },
        SentFile {
            name: "underskjema",
            content_type: "application/xml",
            content: sub.into_bytes(),
        },
        SentFile {
            name: "noter",
            content_type: "application/pdf",
            content: notes,
        },
    ];
    if let Some(content) = audit_report {
        files.push(SentFile {
            name: "revisjonsberetning",
            content_type: "application/pdf",
            content,
        });
    }
    Ok(files)
}

pub async fn create(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<CreateRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::AnnualAccountsSubmit,
    )
    .await?;
    crate::terms::require_accepted(&state, company_id).await?;
    let (idporten, rail) = rail(&state)?;
    let Some(code) = rail.machine_note_code.as_deref() else {
        return Err(ApiError::BadRequest(
            filing_obstacle(&state).unwrap_or_default().into(),
        ));
    };
    let files = build_files(&state, company_id, code, &request).await?;
    let prepared = filings::prepare(
        &state.pool,
        company_id,
        request.year,
        request.employees_fte.trim(),
        &files,
        request.correct,
        (rail.today)(),
        person.person_id,
        name(&person),
    )
    .await?;
    let filing = match prepared {
        Prepared::Ready(filing) => filing,
        Prepared::Refused(why) => return Err(ApiError::BadRequest(why)),
    };
    let authorize_url = begin_login(&state, idporten, &filing, person.person_id).await?;
    let events = filings::events(&state.pool, filing.id).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "filing": view(&state, &filing, &events).await?,
            "authorize_url": authorize_url,
        })),
    ))
}

pub async fn authorize(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, filing_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::AnnualAccountsSubmit,
    )
    .await?;
    let (idporten, _) = rail(&state)?;
    let (filing, events) = load(&state, company_id, filing_id).await?;
    let open_job = filings::job_open(&state.pool, company_id, filing_id).await?;
    if !filings::can_authorize(&events, open_job) {
        return Err(ApiError::BadRequest(
            "Denne innsendingen kan ikke godkjennes nå.".into(),
        ));
    }
    if let Some(why) = correction_refused(&state, &filing, &events).await? {
        return Err(ApiError::BadRequest(why));
    }
    let authorize_url = begin_login(&state, idporten, &filing, person.person_id).await?;
    Ok(Json(json!({
        "filing": view(&state, &filing, &events).await?,
        "authorize_url": authorize_url,
    })))
}

#[derive(Deserialize)]
pub struct ApproveRequest {
    code: String,
    state: String,
}

pub async fn approve(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, filing_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<ApproveRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::AnnualAccountsSubmit,
    )
    .await?;
    crate::terms::require_accepted(&state, company_id).await?;
    let (idporten, _) = rail(&state)?;
    let (filing, events) = load(&state, company_id, filing_id).await?;
    let open_job = filings::job_open(&state.pool, company_id, filing_id).await?;
    if !filings::can_authorize(&events, open_job) {
        return Err(ApiError::BadRequest(
            "Denne innsendingen kan ikke godkjennes nå.".into(),
        ));
    }
    if let Some(why) = correction_refused(&state, &filing, &events).await? {
        return Err(ApiError::BadRequest(why));
    }
    // Used up here, whatever happens next: a sign-in works once.
    let sealed = filings::take_login(
        &state.pool,
        filing_id,
        person.person_id,
        &sha256(request.state.as_bytes()),
    )
    .await?
    .ok_or_else(|| {
        ApiError::BadRequest("Innloggingen er utløpt eller allerede brukt. Prøv igjen.".into())
    })?;
    let pending = PendingLogin::open(idporten, &sealed)?;
    // What the person saw is what is sent. With an instance on record the
    // worker makes this check, since only it can tell what has left.
    if filings::instance_url(&events).is_none() && !filings::unchanged(&state.pool, &filing).await?
    {
        return Err(ApiError::BadRequest(
            "Regnskapet er endret siden du startet. Se over årsregnskapet og godkjenn på nytt."
                .into(),
        ));
    }
    let approval = pending.redeem(idporten, &request.code, filing_id).await?;
    let approver = Approver {
        person_id: person.person_id,
        name: name(&person).to_string(),
        sub: approval.sub.clone(),
        acr: approval.acr.clone(),
        auth_time: approval.auth_time,
    };
    let sealed_token =
        seal(&idporten.key, approval.access_token.as_bytes()).map_err(anyhow::Error::from)?;
    let job_id = match filings::approve(
        &state.pool,
        &filing,
        idporten.client.issuer(),
        idporten.client.client_id(),
        &approver,
        &sealed_token,
        Utc::now() + Duration::seconds(approval.expires_in),
    )
    .await?
    {
        ApprovalOutcome::Approved { job_id } => job_id,
        ApprovalOutcome::NotApprovable => {
            return Err(ApiError::BadRequest(
                "Denne innsendingen er endret mens du logget inn, så den ble ikke godkjent. \
                 Se status og prøv igjen."
                    .into(),
            ));
        }
        ApprovalOutcome::WrongIdentity => {
            return Err(ApiError::BadRequest(
                "Du logget inn i ID-porten som en annen person enn den som er knyttet til \
                 brukeren din i regnmed. Innsendingen er ikke godkjent. Logg inn med din \
                 egen eID."
                    .into(),
            ));
        }
    };
    crate::jobs::enqueue(&state, job_id).await;
    let events = filings::events(&state.pool, filing_id).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "filing": view(&state, &filing, &events).await?, "job_id": job_id })),
    ))
}

pub async fn abandon(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, filing_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::AnnualAccountsSubmit,
    )
    .await?;
    let (filing, _) = load(&state, company_id, filing_id).await?;
    if !filings::abandon(&state.pool, &filing, name(&person)).await? {
        return Err(ApiError::BadRequest(
            "Denne innsendingen kan ha nådd Altinn og kan ikke avbrytes.".into(),
        ));
    }
    let events = filings::events(&state.pool, filing_id).await?;
    Ok(Json(view(&state, &filing, &events).await?))
}

#[derive(Deserialize)]
pub struct CloseRequest {
    #[serde(rename = "notat")]
    note: String,
    #[serde(rename = "sjekket_altinn")]
    checked_altinn: bool,
    /// `levert` or `ikke_levert`: what the person found in Altinn.
    #[serde(rename = "funn")]
    finding: String,
}

/// A person has looked in Altinn and closes a filing nobody can settle by
/// machine. Their finding is recorded as theirs, never as a receipt.
pub async fn close_unresolved(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, filing_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<CloseRequest>,
) -> Result<Json<Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::AnnualAccountsSubmit,
    )
    .await?;
    let note = request.note.trim();
    let Some(finding) = filings::Finding::parse(&request.finding)
        .filter(|_| request.checked_altinn && !note.is_empty() && note.chars().count() <= 2000)
    else {
        return Err(ApiError::BadRequest(
            "Bekreft at du har sjekket Altinn, velg om årsregnskapet er levert, og skriv hva du \
             fant (høyst 2000 tegn)."
                .into(),
        ));
    };
    let (filing, _) = load(&state, company_id, filing_id).await?;
    if !filings::close_unresolved(
        &state.pool,
        &filing,
        person.person_id,
        name(&person),
        finding,
        note,
    )
    .await?
    {
        return Err(ApiError::BadRequest(
            "Bare en uavklart innsending uten aktiv jobb kan lukkes.".into(),
        ));
    }
    let events = filings::events(&state.pool, filing_id).await?;
    Ok(Json(view(&state, &filing, &events).await?))
}

pub async fn file(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, filing_id, file_name)): Path<(Uuid, Uuid, String)>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let (filing, _) = load(&state, company_id, filing_id).await?;
    let (bytes, content_type) = filings::file(&state.pool, filing.id, &file_name)
        .await?
        .ok_or(ApiError::NotFound)?;
    let content_type = safe_content_type(&content_type);
    let extension = match content_type {
        "application/pdf" => "pdf",
        "application/json" => "json",
        _ => "xml",
    };
    Ok(file_response(
        Vis::Attachment,
        &format!("arsregnskap-{}-{file_name}.{extension}", filing.year),
        content_type,
        bytes,
    ))
}
