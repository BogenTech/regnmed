//! Næringsspesifikasjonen til skattemeldingen (#11, docs/skattemelding.md):
//! the resultatregnskap and balanseregnskap an AS files with its
//! skattemelding, built from the ledger as a preview, and «Godkjenn og send»
//! through Skatteetaten's Altinn app. An enkeltpersonforetak's goes with the
//! owner's own skattemelding (#420), approved by the owner only.
//!
//! - GET  /companies/{id}/reports/skattemelding?year=  → JSON preview
//! - GET  /companies/{id}/tax-return-filings?year=
//! - POST /companies/{id}/tax-return-filings             store it, start the sign-in
//! - GET  /companies/{id}/tax-return-filings/{fid}
//! - POST /companies/{id}/tax-return-filings/{fid}/authorize
//! - POST /companies/{id}/tax-return-filings/{fid}/approve
//! - POST /companies/{id}/tax-return-filings/{fid}/abandon
//! - POST /companies/{id}/tax-return-filings/{fid}/close-unresolved
//! - GET  /companies/{id}/tax-return-filings/{fid}/files/{name}
//!
//! The sign-in is the mva-melding's (`vat_filing`): one ID-porten login per
//! filing, finished only by the person who started it. That person's token
//! fetches the skattemelding, has it controlled, and confirms it in Altinn.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{Duration, Utc};
use regnmed_core::hash::sha256;
use regnmed_core::secret::seal;
use regnmed_core::tax_return::{BusinessSpecification, version};
use regnmed_db::tax_return_filing::{
    self as filings, ApprovalOutcome, Approver, Event, Filing, Prepared,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::herding::{Vis, file_response, safe_content_type};
use crate::vat_filing::{LOGIN_MINUTES, PendingLogin, name, random};
use crate::{AppState, IdportenRail};

#[derive(Deserialize)]
pub struct TaxReturnQuery {
    year: Option<i32>,
}

/// What stops this year from being filed as the ledger stands.
async fn obstacles(
    state: &AppState,
    company_id: Uuid,
    year: i32,
    spec: &BusinessSpecification,
) -> Result<Vec<String>, ApiError> {
    let (_, end) = regnmed_core::fiscal_year::period(year)
        .ok_or_else(|| ApiError::BadRequest("invalid year".into()))?;
    let mut obstacles = Vec::new();
    if Utc::now().date_naive() <= end {
        obstacles.push(format!("Inntektsåret {year} er ikke over."));
    }
    let settings = regnmed_db::company_settings(&state.pool, company_id).await?;
    // ANS/DA file a selskapsmelding: another document, not built.
    match settings.org_form.as_deref() {
        Some("AS" | "ENK") => {}
        Some(form) => obstacles.push(format!(
            "Skattemelding fra regnmed er bare bygget for aksjeselskap (AS) og enkeltpersonforetak \
             (ENK). Organisasjonsformen er {form}."
        )),
        None => obstacles.push(
            "Organisasjonsformen er ukjent. Hent opplysningene fra Enhetsregisteret under Administrasjon → Firmaopplysninger."
                .into(),
        ),
    }
    obstacles.extend(spec.obstacles.iter().cloned());
    Ok(obstacles)
}

/// What stops filing from regnmed, independent of the figures.
fn filing_obstacle(state: &AppState) -> Option<&'static str> {
    state
        .idporten
        .as_ref()
        .and_then(|r| r.tax_return.as_ref())
        .is_none()
        .then_some(
            "Innsending av skattemelding fra regnmed er ikke slått på. Før tallene inn i \
             næringsspesifikasjonen i skattemeldingen på skatteetaten.no.",
        )
}

pub async fn tax_return(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(query): Query<TaxReturnQuery>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::ReportRead).await?;
    let today = Utc::now().date_naive();
    let year = query
        .year
        .unwrap_or_else(|| regnmed_core::fiscal_year::of(today) - 1);
    regnmed_core::fiscal_year::period(year)
        .ok_or_else(|| ApiError::BadRequest("invalid year".into()))?;
    let spec = filings::business_specification(&state.pool, company_id, year).await?;
    let obstacles = obstacles(&state, company_id, year, &spec).await?;

    let lines: Vec<Value> = spec
        .lines
        .iter()
        .map(|l| {
            json!({
                "del": l.heading,
                "kode": l.code,
                "kontoer": l.accounts,
                "belop_ore": l.amount_ore,
            })
        })
        .collect();
    let filing_obstacle = filing_obstacle(&state);
    let taxable = spec.income_before_tax_ore();
    let personal = spec.sole_proprietor.as_ref().map(|sole| {
        json!({
            "privatuttak_ore": sole.withdrawals_ore,
            "privat_innskudd_ore": sole.contributions_ore,
            "kapitalinntekt_ore": sole.capital_income_ore,
            "skjermingsgrunnlag_ore": sole.shield_after_debt_ore(),
            "skjermingsrente_bp": sole.shield_rate_bp,
            "skjermingsfradrag_ore": sole.shield_deduction_ore(),
            "personinntekt_ore": sole.personal_income_ore(taxable),
        })
    });
    // sktfvf. § 8-2: 31 May for upersonlige and for a person with
    // næringsinntekt, an enkeltpersonforetak's owner too.
    Ok(Json(json!({
        "ar": year,
        "enkeltpersonforetak": personal,
        "versjon": version(year).ok().map(|v| json!({
            "naeringsspesifikasjon": format!("v{}", v.business_specification),
            "skattemelding": format!("v{}", v.corporate_return),
            "kilde": v.source,
        })),
        "linjer": lines,
        "driftsinntekter_ore": spec.operating_revenue_ore(),
        "driftskostnader_ore": spec.operating_cost_ore(),
        "arsresultat_ore": spec.annual_result_ore(),
        "eiendeler_ore": spec.assets_ore(),
        "egenkapital_og_gjeld_ore": spec.equity_and_liabilities_ore(),
        // What regnmed puts in the skattemelding as næringsinntekt, formue
        // and gjeld.
        "inntekt_for_skatt_ore": spec.income_before_tax_ore(),
        "formue_ore": spec.wealth_ore(),
        "gjeld_ore": spec.debt_ore(),
        "advarsler": spec.warnings,
        "frist": format!("{}-05-31", year + 1),
        "innsending_mulig": filing_obstacle.is_none() && obstacles.is_empty(),
        "hindringer": obstacles,
        "innsending": filing_obstacle,
    })))
}

fn rail(state: &AppState) -> Result<&IdportenRail, ApiError> {
    let off = || ApiError::BadRequest(filing_obstacle(state).unwrap_or_default().into());
    let idporten = state.idporten.as_deref().ok_or_else(off)?;
    idporten.tax_return.as_ref().ok_or_else(off)?;
    Ok(idporten)
}

async fn view(state: &AppState, filing: &Filing, events: &[Event]) -> Result<Value, ApiError> {
    let open_job = filings::job_open(&state.pool, filing.company_id, filing.id).await?;
    let status = filings::status(events);
    let approved = filings::approved_by(events);
    let problem = events
        .iter()
        .rev()
        .find(|e| e.detail.get("melding").is_some() || e.detail.get("avvik").is_some())
        .filter(|e| e.kind == status);
    let sent = events.iter().find(|e| e.kind == "sendt");
    let answered = events
        .iter()
        .find(|e| matches!(e.kind.as_str(), "kvittert" | "avvist"));
    Ok(json!({
        "id": filing.id,
        "year": filing.year,
        "status": status,
        // The owner's own skattemelding, sent ikkeKomplett: they finish it.
        "personlig": filings::personal(events),
        "requested_by": filing.requested_by,
        "created_at": filing.created_at.to_rfc3339(),
        "godkjent_av": approved.and_then(|e| e.detail["name"].as_str()),
        "godkjent_at": approved.map(|e| e.created_at.to_rfc3339()),
        "sendt_at": sent.map(|e| e.created_at.to_rfc3339()),
        "bekreftet_i_altinn": sent.is_some_and(|e| e.detail["utenfor_regnmed"] == true),
        "kvittert_at": answered.map(|e| e.created_at.to_rfc3339()),
        "melding": problem.and_then(|e| e.detail["melding"].as_str()),
        "avvik": problem.and_then(|e| e.detail.get("avvik")).cloned().unwrap_or(json!([])),
        "mangler_altinn_rett": problem.is_some_and(|e| e.detail["mangler_altinn_rett"] == true),
        "filer": filings::files(&state.pool, filing.id).await?,
        "jobb_aktiv": open_job,
        "kan_godkjennes": filings::can_authorize(events, open_job),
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
/// form so the portal returns to the skattemelding: every form comes back
/// through the one redirect registered at ID-porten.
async fn begin_login(
    state: &AppState,
    rail: &IdportenRail,
    filing: &Filing,
    person_id: Uuid,
) -> Result<String, ApiError> {
    let login_state = format!(
        "{}.{}.{}.skattemelding",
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
            regnmed_gov::idporten::TAX_RETURN_SCOPES,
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

#[derive(Deserialize)]
pub struct CreateRequest {
    year: i32,
    /// Which årsregnskap rules the company follows. Stated, never derived:
    /// a small company may choose the general rules.
    #[serde(rename = "smaa_foretak")]
    small_company: Option<bool>,
    /// The person's statements about what the ledger cannot show, and
    /// the skattemelding, sent komplett, must answer
    /// (`regnmed_db::tax_return_filing::STATEMENTS`): no loss carried
    /// forward or konsernbidrag, not børsnotert, no ytelser between the
    /// company and a personal shareholder.
    #[serde(rename = "uten_underskudd_og_konsernbidrag", default)]
    no_losses: bool,
    #[serde(rename = "ikke_boersnotert", default)]
    not_listed: bool,
    #[serde(rename = "uten_ytelser_mellom_aksjonaer_og_selskap", default)]
    no_shareholder_transactions: bool,
    /// An enkeltpersonforetak's owner states instead
    /// (`SOLE_PROPRIETOR_STATEMENTS`).
    #[serde(rename = "uten_regnskapsplikt", default)]
    no_accounting_duty: bool,
    #[serde(rename = "annen_naering", default)]
    other_business: bool,
    #[serde(rename = "hele_inntekten_til_innehaveren", default)]
    all_to_owner: bool,
    #[serde(rename = "drevet_hele_aaret", default)]
    ran_all_year: bool,
    #[serde(rename = "erstatter_mellomlagrede_endringer", default)]
    replaces_saved_changes: bool,
}

pub async fn create(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<CreateRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require(&state, person.person_id, company_id, Right::TaxReturnSubmit).await?;
    crate::terms::require_accepted(&state, company_id).await?;
    let idporten = rail(&state)?;
    regnmed_core::fiscal_year::period(request.year)
        .ok_or_else(|| ApiError::BadRequest("invalid year".into()))?;
    let personal = filings::is_sole_proprietorship(&state.pool, company_id).await?;
    const ELSEWHERE: &str = " Gjelder ikke det, leverer du skattemeldingen på skatteetaten.no.";
    if personal {
        for (stated, why, elsewhere) in [
            (
                request.no_accounting_duty,
                "regnmed sender skattemeldingen bare for et enkeltpersonforetak uten regnskapsplikt \
                 (eiendeler under 20 millioner kroner og høyst 20 årsverk).",
                ELSEWHERE,
            ),
            (
                request.other_business,
                "regnmed sender skattemeldingen bare for annen næring, ikke jordbruk, skogbruk, \
                 fiske, reindrift, familiebarnehage eller skiferproduksjon.",
                ELSEWHERE,
            ),
            (
                request.all_to_owner,
                "regnmed fører hele næringsinntekten og personinntekten på innehaveren, ingenting \
                 på ektefelle.",
                ELSEWHERE,
            ),
            (
                request.ran_all_year,
                "regnmed regner skjermingsfradraget bare for et foretak som var i drift hele året.",
                ELSEWHERE,
            ),
            (
                request.replaces_saved_changes,
                "Bekreft at du vet at innsendingen erstatter endringer du har lagret, men ikke \
                 sendt, i skattemeldingen på skatteetaten.no.",
                "",
            ),
        ] {
            if !stated {
                return Err(ApiError::BadRequest(format!("{why}{elsewhere}")));
            }
        }
    }
    let small_company = match (personal, request.small_company) {
        (true, _) => false,
        (false, Some(small)) => small,
        (false, None) => {
            return Err(ApiError::BadRequest(
                "Oppgi hvilke regler for årsregnskapet selskapet følger.".into(),
            ));
        }
    };
    for (stated, what) in if personal {
        Vec::new()
    } else {
        vec![
            (
                request.no_losses,
                "uten underskudd fra tidligere år og uten konsernbidrag",
            ),
            (
                request.not_listed,
                "som ikke er børsnotert eller heleid av et børsnotert selskap",
            ),
            (
                request.no_shareholder_transactions,
                "uten ytelser mellom selskapet og personlige aksjonærer eller deres nærstående (lån, \
             sikkerhetsstillelse, kjøp, salg eller utleie, utbytte)",
            ),
        ]
    } {
        if !stated {
            return Err(ApiError::BadRequest(format!(
                "regnmed sender skattemeldingen bare for et selskap {what}. Gjelder det ikke selskapet, \
                 leverer du skattemeldingen på skatteetaten.no."
            )));
        }
    }
    let spec = filings::business_specification(&state.pool, company_id, request.year).await?;
    let obstacles = obstacles(&state, company_id, request.year, &spec).await?;
    if !obstacles.is_empty() {
        return Err(ApiError::BadRequest(obstacles.join(" ")));
    }
    let basis = filings::approved_basis(&spec, small_company).map_err(ApiError::BadRequest)?;
    let prepared = filings::prepare(
        &state.pool,
        company_id,
        request.year,
        &basis,
        small_company,
        true,
        personal,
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
    require(&state, person.person_id, company_id, Right::TaxReturnSubmit).await?;
    let idporten = rail(&state)?;
    let (filing, events) = load(&state, company_id, filing_id).await?;
    let open_job = filings::job_open(&state.pool, company_id, filing_id).await?;
    if !filings::can_authorize(&events, open_job) {
        return Err(ApiError::BadRequest(
            "Denne innsendingen kan ikke godkjennes nå.".into(),
        ));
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
    require(&state, person.person_id, company_id, Right::TaxReturnSubmit).await?;
    crate::terms::require_accepted(&state, company_id).await?;
    let idporten = rail(&state)?;
    let (filing, events) = load(&state, company_id, filing_id).await?;
    let open_job = filings::job_open(&state.pool, company_id, filing_id).await?;
    if !filings::can_authorize(&events, open_job) {
        return Err(ApiError::BadRequest(
            "Denne innsendingen kan ikke godkjennes nå.".into(),
        ));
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
            "Regnskapet er endret siden du startet. Se over næringsspesifikasjonen og godkjenn \
             på nytt."
                .into(),
        ));
    }
    let approval = pending.redeem(idporten, &request.code, filing_id).await?;
    let sealed_national_id = if filings::personal(&events) {
        let national_id = owner_national_id(&state, company_id, &approval).await?;
        Some(seal(&idporten.key, national_id.as_bytes()).map_err(anyhow::Error::from)?)
    } else {
        None
    };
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
        sealed_national_id.as_deref(),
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

/// An enkeltpersonforetak's skattemelding is its owner's own, so only the
/// owner approves it: the person who signed in must be born on the day
/// Enhetsregisteret gives for the innehaver. The register holds the birth
/// date, never the fødselsnummer, and a person with access to the
/// company's ledger who shares the owner's birthday is the case this does
/// not catch (docs/skattemelding.md).
async fn owner_national_id(
    state: &AppState,
    company_id: Uuid,
    approval: &regnmed_gov::idporten::Approval,
) -> Result<String, ApiError> {
    let not_owner = || {
        ApiError::BadRequest(
            "Skattemeldingen for et enkeltpersonforetak er innehaverens egen. Bare innehaveren, \
             logget inn med sin egen eID, kan godkjenne den. Innsendingen er ikke godkjent."
                .into(),
        )
    };
    let national_id = approval
        .national_id
        .as_ref()
        .map(|n| n.expose().to_string())
        .ok_or_else(not_owner)?;
    let born = regnmed_core::nin::birth_date(&national_id).ok_or_else(not_owner)?;
    let orgnumber = regnmed_db::company_settings(&state.pool, company_id)
        .await?
        .orgnumber;
    let owners = regnmed_gov::brreg::BrregClient::from_env()
        .owner_birth_dates(&orgnumber)
        .await
        .map_err(|e| {
            eprintln!("tax return: innehaver of {orgnumber} not read: {e:#}");
            ApiError::BadRequest(
                "Enhetsregisteret svarte ikke, så vi kunne ikke se hvem som er innehaver. \
                 Prøv igjen om litt."
                    .into(),
            )
        })?;
    if owners.contains(&born) {
        Ok(national_id)
    } else {
        Err(not_owner())
    }
}

pub async fn abandon(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, filing_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::TaxReturnSubmit).await?;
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
    require(&state, person.person_id, company_id, Right::TaxReturnSubmit).await?;
    let note = request.note.trim();
    let Some(finding) = filings::Finding::parse(&request.finding)
        .filter(|_| request.checked_altinn && !note.is_empty() && note.chars().count() <= 2000)
    else {
        return Err(ApiError::BadRequest(
            "Bekreft at du har sjekket Altinn, velg om skattemeldingen er levert, og skriv hva du \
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
    let extension = if content_type == "application/json" {
        "json"
    } else {
        "xml"
    };
    Ok(file_response(
        Vis::Attachment,
        &format!("skattemelding-{}-{file_name}.{extension}", filing.year),
        content_type,
        bytes,
    ))
}
