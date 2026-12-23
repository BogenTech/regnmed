//! Aksjeeierbok and aksjonærregisteroppgave (docs/aksjonaer.md, #43):
//!
//! - GET/POST /companies/{id}/shareholders            the aksjeeierbok
//! - PUT  /companies/{id}/shareholders/{sid}/contact  contact details
//! - GET/POST /companies/{id}/share-events            events
//! - GET/POST /companies/{id}/dividends               dividend decisions
//!   (`?preview=true` returns the split and keeps nothing)
//! - GET  /companies/{id}/shareholders/transaction-types
//! - GET  /companies/{id}/reports/aksjonaeroppgave?year=&format=
//!
//! Reading is open to every access level — the aksjeeierbok is a
//! register anyone has a right to inspect under aksjeloven §4-5, and a
//! revisor must be able to read it. Recording events requires bokforing
//! or admin.
//!
//! **The fødselsnummer never leaves this layer** in a listing: the JSON
//! carries the birth date, which is what §4-5 asks for. The number goes
//! one way — in

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};

fn shareholder_json(a: &regnmed_db::share_register::Shareholder) -> serde_json::Value {
    json!({
        "id": a.id,
        "kind": a.kind,
        "navn": a.name,
        // §4-5: birth date, not fødselsnummer.
        "fodselsdato": a.birth_date,
        "orgnr": a.orgnumber,
        "utenlandsk_id": a.foreign_id,
        "adresse": a.address,
        "postnummer": a.postal_code,
        "poststed": a.postal_city,
        "landkode": a.country_code,
        "note": a.note,
        "antall_aksjer": a.share_count,
        "andel_bp": a.andel_bp,
    })
}

#[derive(Deserialize)]
pub struct BookQuery {
    /// The aksjeeierbok is a function of a date; today when unset.
    #[serde(rename = "dato")]
    date: Option<chrono::NaiveDate>,
}

pub async fn list_shareholders(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<BookQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterRead,
    )
    .await?;
    let date = q.date.unwrap_or_else(|| chrono::Utc::now().date_naive());
    let book = regnmed_db::share_register::aksjeeierbok(&state.pool, company_id, date)
        .await
        .map_err(ApiError::domain)?;
    let total: i64 = book.iter().map(|a| a.share_count).sum();
    Ok(Json(json!({
        "dato": date,
        "totalt_antall_aksjer": total,
        "aksjonarer": book.iter().map(shareholder_json).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct CreateShareholderRequest {
    kind: String,
    #[serde(rename = "navn")]
    name: String,
    #[serde(rename = "fodselsnummer")]
    nin: Option<String>,
    #[serde(rename = "orgnr")]
    orgnumber: Option<String>,
    #[serde(rename = "utenlandsk_id")]
    foreign_id: Option<String>,
    #[serde(rename = "adresse")]
    address: Option<String>,
    #[serde(rename = "postnummer")]
    postal_code: Option<String>,
    #[serde(rename = "poststed")]
    postal_city: Option<String>,
    #[serde(rename = "landkode")]
    country_code: Option<String>,
    note: Option<String>,
}

pub async fn create_shareholder(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<CreateShareholderRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterWrite,
    )
    .await?;
    let id = regnmed_db::share_register::create_shareholder(
        &state.pool,
        company_id,
        &regnmed_db::share_register::NewShareholder {
            kind: request.kind,
            name: request.name,
            nin: request.nin,
            orgnumber: request.orgnumber,
            foreign_id: request.foreign_id,
            address: request.address,
            postal_code: request.postal_code,
            postal_city: request.postal_city,
            country_code: request.country_code,
            note: request.note,
        },
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "shareholder_id": id })))
}

#[derive(Deserialize)]
pub struct ContactRequest {
    #[serde(rename = "navn")]
    name: String,
    #[serde(rename = "adresse")]
    address: Option<String>,
    #[serde(rename = "postnummer")]
    postal_code: Option<String>,
    #[serde(rename = "poststed")]
    postal_city: Option<String>,
    #[serde(rename = "landkode")]
    country_code: Option<String>,
}

pub async fn update_contact(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, shareholder_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<ContactRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterWrite,
    )
    .await?;
    regnmed_db::share_register::update_shareholder_contact(
        &state.pool,
        company_id,
        shareholder_id,
        &request.name,
        request.address.as_deref(),
        request.postal_code.as_deref(),
        request.postal_city.as_deref(),
        request.country_code.as_deref(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "ok": true })))
}

/// The transaction types, so the portal never hardcodes the list — and
/// so the honest gap is visible in the API: `leverbar` says whether we
/// hold a verified RF-1086 code for it.
pub async fn transaction_types(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterRead,
    )
    .await?;
    let types: Vec<_> = regnmed_core::share_register::ALL
        .iter()
        .map(|t| {
            json!({
                "slug": t.slug(),
                "navn": t.name(),
                "tilgang": t.is_acquisition(),
                "leverbar": t.code().is_some(),
                // The type the other side of a transfer gets, when there is one.
                "motpart_type": t.counterpart().map(|c| c.slug()),
            })
        })
        .collect();
    Ok(Json(json!({ "typer": types })))
}

#[derive(Deserialize)]
pub struct EventQuery {
    year: Option<i32>,
}

pub async fn list_events(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<EventQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterRead,
    )
    .await?;
    let events =
        regnmed_db::share_register::list_hendelser(&state.pool, company_id, q.year).await?;
    Ok(Json(json!({
        "hendelser": events.iter().map(|e| json!({
            "id": e.id,
            "shareholder_id": e.shareholder_id,
            "aksjonar": e.shareholder,
            "type": e.type_,
            "type_navn": e.type_name,
            "dato": e.date,
            "antall": e.quantity,
            "belop_ore": e.amount_ore,
            "motpart": e.counterparty,
            "note": e.note,
            "created_by": e.created_by,
        })).collect::<Vec<_>>()
    })))
}

#[derive(Deserialize)]
pub struct CreateEventRequest {
    shareholder_id: Uuid,
    #[serde(rename = "type")]
    type_: String,
    #[serde(rename = "dato")]
    date: chrono::NaiveDate,
    #[serde(rename = "antall")]
    quantity: i64,
    #[serde(rename = "belop_ore")]
    amount_ore: Option<i64>,
    /// The other side of a transfer, written in the same transaction.
    #[serde(rename = "motpart_id")]
    counterparty_id: Option<Uuid>,
    #[serde(rename = "motpart_type")]
    counterparty_type: Option<String>,
    note: Option<String>,
}

pub async fn create_event(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<CreateEventRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterWrite,
    )
    .await?;
    let id = regnmed_db::share_register::record_hendelse(
        &state.pool,
        company_id,
        request.shareholder_id,
        &request.type_,
        request.date,
        request.quantity,
        request.amount_ore,
        request.counterparty_id,
        request.counterparty_type.as_deref(),
        request.note.as_deref(),
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "event_id": id })))
}

pub async fn list_dividends(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<EventQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterRead,
    )
    .await?;
    let rows = regnmed_db::share_register::list_dividends(&state.pool, company_id, q.year).await?;
    let open = regnmed_db::share_register::open_accruals(&state.pool, company_id).await?;
    Ok(Json(json!({
        "utbytte": rows.iter().map(|u| json!({
            "id": u.id,
            "besluttet_dato": u.decided_date,
            "per_aksje_ore": u.per_share_ore,
            "totalt_ore": u.total_ore,
            "kind": u.kind,
            "voucher_id": u.voucher_id,
            "note": u.note,
            "created_by": u.created_by,
        })).collect::<Vec<_>>(),
        // Set aside by a closing and not adopted yet.
        "avsatt": open.iter().map(|a| json!({
            "ar": a.year,
            "belop_ore": a.amount_ore,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct CreateDividendRequest {
    #[serde(rename = "besluttet_dato")]
    decided_date: chrono::NaiveDate,
    #[serde(rename = "per_aksje_ore")]
    per_share_ore: i64,
    /// `ordinary` adopts the dividend the closing of the year before set
    /// aside, `additional` (tilleggsutbytte) and `extraordinary` do not.
    /// Unset: ordinary while such an accrual is open, else additional.
    kind: Option<String>,
    note: Option<String>,
    /// `totalt_ore` from the preview; refused if the book moved since.
    #[serde(rename = "forventet_totalt_ore")]
    expected_total_ore: Option<i64>,
}

#[derive(Deserialize)]
pub struct DividendQuery {
    /// Compute the split and try the posting, keep nothing.
    #[serde(default)]
    preview: bool,
}

pub async fn create_dividend(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<DividendQuery>,
    Json(request): Json<CreateDividendRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterWrite,
    )
    .await?;
    let vedtak = regnmed_db::share_register::create_dividend(
        &state.pool,
        company_id,
        request.decided_date,
        request.per_share_ore,
        request.kind.as_deref(),
        request.note.as_deref(),
        query.preview,
        request.expected_total_ore,
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "dividend_id": (!query.preview).then_some(vedtak.id),
        "totalt_ore": vedtak.total_ore,
        "kind": vedtak.kind,
        // What the decision books: the whole, or the difference from what
        // the closing had set aside.
        "bokfores_ore": vedtak.posted_ore,
        "voucher_id": vedtak.voucher_id,
        "fordeling": vedtak.split.iter().map(|(name, shares, ore)| json!({
            "navn": name,
            "antall_aksjer": shares,
            "belop_ore": ore,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct ReturnQuery {
    year: i32,
    /// `json` (default) previews; `xml` downloads the filing itself.
    format: Option<String>,
}

/// The RF-1086 filing for one inntektsår.
///
/// The JSON form is a preview a human can check before anything is
/// filed; `format=xml` returns the hovedskjema and every underskjema,
/// each already validated against Skatteetatens XSD by our own tests.
///
/// Submission is NOT here: it needs the Maskinporten scope
/// `skatteetaten:innrapporteringaksjonaerregisteroppgave` plus an Altinn
/// systembruker, neither of which we hold (docs/gov.md). Rendering
/// without pretending to send is the honest half.
pub async fn tax_return(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ReturnQuery>,
) -> Result<Response, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterRead,
    )
    .await?;
    let sett = regnmed_db::share_register::build_return(&state.pool, company_id, q.year)
        .await
        .map_err(ApiError::domain)?;

    // Always rendered, but an error is only fatal when somebody actually
    // asks for the file. The preview must SHOW what is blocking the
    // filing — a blank page helps nobody understand why.
    let hoved = regnmed_core::shareholder_return::render_main_form(&sett.main_form);
    let under: Vec<_> = sett
        .underskjemaer
        .iter()
        .map(|(id, u)| (*id, u, regnmed_core::shareholder_return::render_sub_form(u)))
        .collect();

    if q.format.as_deref() == Some("xml") {
        let hoved = hoved.map_err(|e| ApiError::BadRequest(e.to_string()))?;
        let mut skjemaer = Vec::new();
        for (id, u, xml) in &under {
            let xml = xml
                .as_ref()
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            skjemaer.push(json!({
                "shareholder_id": id,
                "navn": u.name,
                "xml": xml,
            }));
        }
        return Ok(Json(json!({
            "inntektsar": q.year,
            "hovedskjema": hoved,
            "underskjemaer": skjemaer,
        }))
        .into_response());
    }

    let mut hindringer: Vec<String> = Vec::new();
    if let Err(e) = &hoved {
        hindringer.push(e.to_string());
    }
    for (_, u, xml) in &under {
        if let Err(e) = xml {
            hindringer.push(format!("{}: {e}", u.name));
        }
    }

    Ok(Json(json!({
        "leverbar": hindringer.is_empty(),
        "hindringer": hindringer,
        "inntektsar": q.year,
        "antall_aksjonarer": under.len(),
        "antall_aksjer": sett.main_form.share_count.this_year,
        "antall_aksjer_fjoraret": sett.main_form.share_count.last_year,
        "aksjekapital_ore": sett.main_form.share_capital.this_year,
        "palydende_ore": sett.main_form.nominal_value_ore.this_year,
        "utbytte": sett.main_form.dividend.iter().map(|u| json!({
            "dato": u.date,
            "per_aksje_ore": u.per_share_ore,
            "totalt_ore": u.total_ore,
        })).collect::<Vec<_>>(),
        "aksjonarer": sett.underskjemaer.iter().map(|(id, u)| json!({
            "shareholder_id": id,
            "navn": u.name,
            "antall_fjoraret": u.share_count.last_year,
            "antall": u.share_count.this_year,
            "antall_bevegelser": u.movements.len(),
        })).collect::<Vec<_>>(),
    }))
    .into_response())
}

#[derive(Deserialize)]
pub struct SubmissionQuery {
    year: i32,
    /// A new complete oppgave for a year already delivered.
    #[serde(default, rename = "korriger")]
    correct: bool,
}

fn submission_json(
    s: &regnmed_db::shareholder_return_submission::Submission,
    status: &regnmed_db::shareholder_return_submission::SubmissionStatus,
) -> serde_json::Value {
    use regnmed_db::shareholder_return_submission::SubmissionStatus::*;
    let mut v = json!({
        "id": s.id,
        "inntektsar": s.income_year,
        "antall_underskjema": s.sub_forms.len(),
        "status": status.slug(),
        "opprettet_av": s.created_by,
        "opprettet": s.created_at,
    });
    match status {
        NotDelivered { last_error } => v["siste_feil"] = json!(last_error),
        Delivered {
            dialog_id,
            forsendelse_id,
            reference,
            at,
            outcome,
        } => {
            v["kvittering"] = json!({
                "dialog_id": dialog_id,
                "forsendelse_id": forsendelse_id,
                "leveranse_referanse": reference,
                "mottatt": at,
            });
            if let Some(o) = outcome {
                v["svar"] = json!({
                    "tittel": o["title"],
                    "dokumenter": o["documents"],
                });
            }
        }
    }
    v
}

/// The year's filings to Skatteetaten, newest first.
pub async fn list_tax_return_submissions(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<SubmissionQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterRead,
    )
    .await?;
    let rows = regnmed_db::shareholder_return_submission::list_submissions(
        &state.pool,
        company_id,
        q.year,
    )
    .await?;
    Ok(Json(json!({
        "innsending_mulig": state.shareholder_return.is_some(),
        "innsendinger": rows.iter().map(|(s, st)| submission_json(s, st)).collect::<Vec<_>>(),
    })))
}

/// Files the year's oppgave with Skatteetaten (docs/aksjonaer.md,
/// «Innsending»): stored first, sent second, so a failed attempt is
/// retried with the same keys and never files twice.
pub async fn submit_tax_return(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<SubmissionQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterWrite,
    )
    .await?;
    let Some(rail) = state.shareholder_return.clone() else {
        return Err(ApiError::BadRequest(
            "innsending av aksjonærregisteroppgaven er ikke satt opp på denne serveren \
             (Maskinporten)"
                .into(),
        ));
    };
    crate::terms::require_accepted(&state, company_id).await?;
    let by = person.display();
    let s = regnmed_db::shareholder_return_submission::prepare_submission(
        &state.pool,
        company_id,
        q.year,
        q.correct,
        by,
    )
    .await
    .map_err(ApiError::domain)?;
    let orgnumber = regnmed_db::company_settings(&state.pool, company_id)
        .await?
        .orgnumber;
    use regnmed_gov::shareholder_return::Form;
    let subs: Vec<_> = s
        .sub_forms
        .iter()
        .map(|(_, xml, key)| Form {
            xml,
            idempotency_key: *key,
        })
        .collect();
    let route = regnmed_db::altinn_agent::route(
        &state.pool,
        company_id,
        regnmed_db::altinn_agent::Acting::Person(person.person_id),
        "shareholder_return",
        s.id,
    )
    .await?;
    let tokens = rail.tokens.via(&route);
    match rail
        .client
        .submit(
            &tokens,
            &orgnumber,
            s.income_year,
            Form {
                xml: &s.main_form,
                idempotency_key: s.main_key,
            },
            &subs,
            s.confirm_key,
        )
        .await
    {
        Ok(receipt) => {
            regnmed_db::shareholder_return_submission::record_receipt(
                &state.pool,
                s.id,
                &receipt.dialog_id,
                &receipt.forsendelse_id,
                receipt.oppgavegivers_leveranse_referanse.as_deref(),
                by,
            )
            .await?;
            crate::payroll::ensure_event_subscription(
                &state,
                &tokens,
                &rail.events,
                rail.events_endpoint.as_deref(),
                company_id,
                &orgnumber,
                regnmed_gov::altinn_events::SHAREHOLDER_RETURN_RESOURCE,
                by,
            )
            .await;
        }
        Err(e) => {
            let e = format!("{e:#}");
            regnmed_db::shareholder_return_submission::record_failure(&state.pool, s.id, &e, by)
                .await?;
            return Err(ApiError::BadRequest(format!(
                "Skatteetaten tok ikke imot aksjonærregisteroppgaven: {e}. Den er lagret og \
                 sendes uendret (samme idempotensnøkler) neste gang du sender, så lenge \
                 aksjeeierboken ikke er endret — den leveres ikke to ganger."
            )));
        }
    }
    let (s, status) =
        regnmed_db::shareholder_return_submission::submission(&state.pool, company_id, s.id)
            .await?;
    Ok(Json(submission_json(&s, &status)))
}

/// Fetches Skatteetaten's answer (godkjent/avvist) for a delivered filing
/// from Dialogporten and stores it. Answers with the filing as it stands —
/// still `levert` while Skatteetaten has not answered.
pub async fn tax_return_outcome(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, submission_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterRead,
    )
    .await?;
    let Some(rail) = state.shareholder_return.clone() else {
        return Err(ApiError::BadRequest(
            "innsending av aksjonærregisteroppgaven er ikke satt opp på denne serveren \
             (Maskinporten)"
                .into(),
        ));
    };
    use regnmed_db::shareholder_return_submission as db;
    db::submission(&state.pool, company_id, submission_id)
        .await
        .map_err(|_| ApiError::NotFound)?;
    // A filing delivered before the subscription existed gets one here, so
    // the next answer in its dialog arrives by itself.
    let orgnumber = regnmed_db::company_settings(&state.pool, company_id)
        .await?
        .orgnumber;
    let acting = regnmed_db::altinn_agent::Acting::Person(person.person_id);
    let route = regnmed_db::altinn_agent::route(
        &state.pool,
        company_id,
        acting,
        "shareholder_return",
        submission_id,
    )
    .await?;
    crate::payroll::ensure_event_subscription(
        &state,
        &rail.tokens.via(&route),
        &rail.events,
        rail.events_endpoint.as_deref(),
        company_id,
        &orgnumber,
        regnmed_gov::altinn_events::SHAREHOLDER_RETURN_RESOURCE,
        person.display(),
    )
    .await;
    fetch_outcome(
        &state,
        &rail,
        company_id,
        submission_id,
        person.display(),
        acting,
    )
    .await
    .map_err(|e| ApiError::domain(e.context("kunne ikke hente svaret")))?;
    let (s, status) = db::submission(&state.pool, company_id, submission_id).await?;
    Ok(Json(submission_json(&s, &status)))
}

/// One of Skatteetaten's feedback documents for a filing (tilbakemelding
/// PDF/XML), fetched through the API with the filing's own system user —
/// the Dialogporten link is to Skatteetaten's web, which a machine cannot
/// open. Downloaded, not shown: Skatteetaten's bytes, not ours.
pub async fn tax_return_document(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, submission_id, index)): Path<(Uuid, Uuid, usize)>,
) -> Result<axum::response::Response, ApiError> {
    require(
        &state,
        person.person_id,
        company_id,
        Right::ShareRegisterRead,
    )
    .await?;
    use regnmed_db::shareholder_return_submission as db;
    let (s, status) = db::submission(&state.pool, company_id, submission_id)
        .await
        .map_err(|_| ApiError::NotFound)?;
    let db::SubmissionStatus::Delivered {
        outcome: Some(outcome),
        ..
    } = status
    else {
        return Err(ApiError::NotFound);
    };
    let outcome: regnmed_gov::shareholder_return::Outcome =
        serde_json::from_value(outcome).map_err(ApiError::domain)?;
    let (name, url) = outcome
        .documents
        .into_iter()
        .nth(index)
        .ok_or(ApiError::NotFound)?;
    let Some(rail) = state.shareholder_return.clone() else {
        return Err(ApiError::BadRequest(
            "innsending av aksjonærregisteroppgaven er ikke satt opp på denne serveren \
             (Maskinporten)"
                .into(),
        ));
    };
    let orgnumber = regnmed_db::company_settings(&state.pool, company_id)
        .await?
        .orgnumber;
    let route = regnmed_db::altinn_agent::route(
        &state.pool,
        company_id,
        regnmed_db::altinn_agent::Acting::Person(person.person_id),
        "shareholder_return",
        s.id,
    )
    .await?;
    let doc = rail
        .client
        .document(&rail.tokens.via(&route), &orgnumber, s.income_year, &url)
        .await
        .map_err(|e| ApiError::domain(e.context("kunne ikke hente dokumentet")))?;
    Ok(crate::herding::file_response(
        crate::herding::Vis::Attachment,
        &name,
        &doc.content_type,
        doc.bytes,
    ))
}

/// Fetches Skatteetaten's answer for a delivered filing that still waits
/// for it, and stores it when it exists. Shared by the button and the
/// Altinn event.
async fn fetch_outcome(
    state: &AppState,
    rail: &crate::ShareholderReturnRail,
    company_id: Uuid,
    submission_id: Uuid,
    by: &str,
    acting: regnmed_db::altinn_agent::Acting,
) -> anyhow::Result<()> {
    use regnmed_db::shareholder_return_submission as db;
    let (s, status) = db::submission(&state.pool, company_id, submission_id).await?;
    let db::SubmissionStatus::Delivered {
        dialog_id,
        forsendelse_id,
        outcome: None,
        ..
    } = &status
    else {
        return Ok(());
    };
    let orgnumber = regnmed_db::company_settings(&state.pool, company_id)
        .await?
        .orgnumber;
    let route = regnmed_db::altinn_agent::route(
        &state.pool,
        company_id,
        acting,
        "shareholder_return",
        submission_id,
    )
    .await?;
    if let Some(o) = rail
        .client
        .outcome(
            &rail.tokens.via(&route),
            &orgnumber,
            dialog_id,
            forsendelse_id,
        )
        .await?
    {
        db::record_outcome(&state.pool, s.id, serde_json::to_value(o)?, by).await?;
    }
    Ok(())
}

/// An Altinn event named an aksjonærregisteroppgave dialog
/// (`/webhooks/altinn`). The event is untrusted: it only picks which of
/// OUR waiting filings to look at, through our own authenticated client.
/// Failures are logged; the button stays the fallback.
pub(crate) async fn outcome_event(state: &AppState, dialog_id: &str) {
    let Some(rail) = state.shareholder_return.clone() else {
        return;
    };
    let waiting = match regnmed_db::shareholder_return_submission::awaiting_outcome_for_dialog(
        &state.pool,
        dialog_id,
    )
    .await
    {
        Ok(waiting) => waiting,
        Err(e) => {
            eprintln!("altinn events: looking up dialog {dialog_id}: {e:#}");
            return;
        }
    };
    for (company_id, submission_id) in waiting {
        if let Err(e) = fetch_outcome(
            state,
            &rail,
            company_id,
            submission_id,
            "altinn-events",
            regnmed_db::altinn_agent::Acting::FollowUp,
        )
        .await
        {
            eprintln!("altinn events: answer for filing {submission_id}: {e:#}");
        }
    }
}
