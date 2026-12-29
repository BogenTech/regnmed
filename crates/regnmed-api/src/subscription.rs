//! Abonnement i portalen (#65, #74 — docs/abonnement.md §5).
//!
//! Self-service signup goes through Stripe Checkout in SUBSCRIPTION mode:
//! the card is stored and the recurring schedule starts in one step, and
//! it keeps recurring until somebody cancels. Stripe owns the repetition
//! and the retry clock; card data never touches us.
//!
//! What stays ours, and is the reason this module is not a thin proxy:
//! the coverage rows the access guard reads, the price list the Stripe
//! Prices are created FROM, and the bookkeeping — every paid invoice
//! becomes a voucher in the ops company's hovedbok, because
//! bokføringsloven does not care who collected the money.
//!
//! The webhook is the only source of "paid", and it is idempotent all the
//! way down (unique payment_intent and stripe_invoice_id in the log).
//!
//! Without STRIPE_SECRET_KEY/STRIPE_WEBHOOK_SECRET the card rail is OFF:
//! signup writes the coverage row directly, which is how ops-agreed
//! invoicing works — the NATS pattern, no pretending.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::{AppState, StripeCfg};

fn client(cfg: &StripeCfg) -> regnmed_gov::stripe::Stripe {
    regnmed_gov::stripe::Stripe::new(&cfg.secret_key, cfg.api_base.as_deref())
}

/// Status, plan, price list and card — what the portal's abonnement card
/// trenger i ett kall.
pub async fn subscription_status(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyRead).await?;
    let status = regnmed_db::subscription::status_for(&state.pool, company_id).await?;
    use regnmed_core::subscription::Status;
    let date = match status {
        Status::Active => None,
        Status::Trial { to } => Some(to),
        Status::Grace { blocked_from } => Some(blocked_from),
        Status::Blocked { since } => Some(since),
    };
    let card = regnmed_db::subscription::card_for(&state.pool, company_id).await?;
    let today = chrono::Utc::now().date_naive();
    let current = regnmed_db::plans::plan_for_company(&state.pool, company_id).await?;
    let planer = choosable_plans(&state, today, current.as_ref().map(|c| c.slug.as_str())).await?;
    let usage = regnmed_db::plans::usage(
        &state.pool,
        company_id,
        regnmed_core::fiscal_year::of(today),
    )
    .await?;
    let limit =
        |f: fn(&regnmed_db::plans::CompanyPlan) -> Option<i32>| current.as_ref().and_then(f);
    let bilag_grense = limit(|c| c.voucher_limit);
    // The Stripe subscription, when the company is on that rail. Its
    // presence is what tells the portal to offer "si opp" rather than
    // "kontakt drift" — companies from before the Stripe rail keep the
    // old arrangement and have nothing to cancel here.
    let abo = regnmed_db::subscription::stripe_abo_for(&state.pool, company_id).await?;
    let payer = regnmed_db::firm_billing::payer_for(&state.pool, company_id, today).await?;
    let continues = match &payer {
        Some(p) if p.valid_to.is_some() => {
            regnmed_db::firm_billing::coverage_continues(&state.pool, company_id).await?
        }
        _ => true,
    };
    Ok(Json(json!({
        "status": status.slug(),
        // A firm pays for the subscription (#423). Paying gives the firm no
        // rights here; `til` is set once it has let go.
        "betaler": payer.map(|p| json!({
            "byra": p.firm_name,
            "fra": p.valid_from.to_string(),
            "til": p.valid_to.map(|d| d.to_string()),
            // After `til`: the company is billed itself (it took payment
            // back), or has to sign up itself (the firm let go).
            "selv_etter": continues,
        })),
        "dato": date.map(|d| d.to_string()),
        "planer": planer,
        "pakke": current.as_ref().map(|c| json!({ "slug": c.slug, "navn": c.name })),
        "tillegg": regnmed_db::bank_feed::active_addons(&state.pool, company_id).await?,
        // Soft for vouchers (bookkeeping is never blocked), hard for employees
        // and integrations (refused where they are created: plans::ensure_room).
        "bruk": {
            "bilag": usage.vouchers,
            "bilag_grense": bilag_grense,
            "ansatte": usage.employees,
            "ansatte_grense": limit(|c| c.employee_limit),
            "integrasjoner": usage.integrations,
            "integrasjoner_grense": limit(|c| c.integration_limit),
            "over_bilag": bilag_grense.is_some_and(|g| usage.vouchers > i64::from(g)),
        },
        "kort": card.filter(|k| k.active).map(|k| json!({ "brand": k.brand, "last4": k.last4 })),
        "kort_mulig": state.stripe.is_some(),
        "abonnement": abo.map(|a| json!({
            "plan": a.plan,
            "interval": a.interval,
            "status": a.status,
            // Set once cancelled: the day coverage actually ends. Until
            // then the customer keeps what they have paid for.
            "sies_opp": a.cancel_at.map(|d| d.date_naive().to_string()),
        })),
    })))
}

#[derive(Deserialize)]
pub struct CardSetupRequest {
    /// The page the user is sent back to; defaults to the portal's front
    /// page for the company. Always relative to our own origin.
    #[serde(default)]
    pub return_path: Option<String>,
}

/// Starter kortregistreringen: oppretter (eller gjenbruker)
/// the Stripe customer and answers with the Checkout URL the portal sends
/// the user to. The card comes back via the webhook.
pub async fn card_setup(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<CardSetupRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let Some(cfg) = &state.stripe else {
        return Err(ApiError::BadRequest(
            "kortbetaling er ikke satt opp på denne installasjonen (STRIPE_SECRET_KEY mangler)"
                .into(),
        ));
    };
    let stripe = client(cfg);

    let origin = headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let path = request
        .return_path
        .unwrap_or_else(|| format!("/#/c/{company_id}/oversikt"));
    let success = format!("{origin}{path}");

    let customer = match regnmed_db::subscription::card_for(&state.pool, company_id).await? {
        Some(card) => card.stripe_customer_id,
        None => {
            let (name, orgnumber): (String, String) =
                sqlx::query_as("select name, orgnr from company where id = $1")
                    .bind(company_id)
                    .fetch_one(&state.pool)
                    .await
                    .map_err(anyhow::Error::from)?;
            stripe
                .create_customer(&company_id.to_string(), &name, &orgnumber)
                .await?
        }
    };
    let url = stripe
        .create_setup_session(&customer, &company_id.to_string(), &success, &success)
        .await?;
    Ok(Json(json!({ "url": url })))
}

#[derive(Deserialize)]
pub struct StartRequest {
    pub plan: String,
    /// `month` (default) or `year`.
    #[serde(default)]
    pub interval: Option<String>,
    #[serde(default)]
    pub return_path: Option<String>,
}

/// Finds — or creates — the Stripe Price mirroring our price list for a
/// plan and interval.
///
/// OUR list stays authoritative: the Price is created FROM it, never the
/// other way round, and a price change makes a new immutable Stripe Price
/// rather than editing one. Existing subscriptions keep the Price they
/// were created with, which is grandfathering for free — the same
/// property dated price rows give us everywhere else.
async fn sync_price(
    state: &AppState,
    cfg: &StripeCfg,
    plan: &str,
    interval: &str,
    today: chrono::NaiveDate,
) -> Result<String, ApiError> {
    let gross = regnmed_db::subscription::gross_before(
        &state.pool,
        drift_company(state).await?,
        plan,
        interval,
        today,
    )
    .await?;
    if let Some((price_id, kjent)) =
        regnmed_db::subscription::stripe_price_for(&state.pool, plan, interval).await?
    {
        if kjent == gross {
            return Ok(price_id);
        }
    }
    let name = format!("regnmed {plan}");
    let price_id = client(cfg)
        .create_price(&name, gross, interval, plan)
        .await?;
    regnmed_db::subscription::save_stripe_price(
        &state.pool,
        plan,
        interval,
        gross,
        &price_id,
        &format!("synkronisert fra prislisten {today}"),
    )
    .await?;
    Ok(price_id)
}

/// Selvbetjent tegning. With Stripe configured this returns a Checkout
/// URL in SUBSCRIPTION mode: the card is stored and the recurring
/// schedule starts in one step, and it keeps recurring until somebody
/// cancels. Coverage is opened by the webhook, not here — the payment
/// provider confirming is what makes it real.
///
/// Without Stripe (self-hosted, no card rail) it falls back to writing
/// the coverage row directly, which is how ops-agreed invoicing works.
pub async fn start_subscription(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<StartRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    crate::access::refuse_if_closed(&state, company_id).await?;
    let today = chrono::Utc::now().date_naive();
    let interval = request.interval.as_deref().unwrap_or("month");
    if interval != "month" && interval != "year" {
        return Err(ApiError::BadRequest(
            "intervallet må være «month» eller «year»".into(),
        ));
    }
    // Only a plan that is for sale today: listed, a package (not an add-on),
    // with a price in force. Grandfathered plans are kept, never sold anew.
    // A grandfathered customer may restart on the plan of its last coverage
    // after a lapse; everyone else chooses among what is for sale.
    let last = regnmed_db::plans::last_plan(&state.pool, company_id).await?;
    if !choosable_plans(&state, today, last.as_deref())
        .await?
        .iter()
        .any(|p| p["plan"] == request.plan.as_str())
    {
        return Err(ApiError::BadRequest("planen kan ikke velges".into()));
    }
    if let Some(why) = regnmed_db::plans::fits(
        &state.pool,
        company_id,
        &request.plan,
        regnmed_core::fiscal_year::of(today),
    )
    .await?
    {
        return Err(ApiError::BadRequest(why));
    }

    if regnmed_db::subscription::stripe_abo_for(&state.pool, company_id)
        .await?
        .is_some()
    {
        return Err(ApiError::BadRequest(
            "selskapet har allerede et løpende abonnement".into(),
        ));
    }
    refuse_if_firm_pays(&state, company_id).await?;

    let Some(cfg) = &state.stripe else {
        // No card rail: ops-agreed invoicing, coverage written directly.
        if regnmed_db::subscription::status_for(&state.pool, company_id)
            .await?
            .slug()
            == "aktiv"
        {
            return Err(ApiError::BadRequest(
                "abonnementet er allerede aktivt".into(),
            ));
        }
        let name = person.display();
        regnmed_db::subscription::open_coverage(
            &state.pool,
            company_id,
            &request.plan,
            today,
            None,
            &format!("selvbetjent i portalen av {name}"),
            name,
        )
        .await?;
        return Ok(Json(json!({ "status": "aktiv" })));
    };

    let price_id = sync_price(&state, cfg, &request.plan, interval, today).await?;
    let stripe = client(cfg);
    let customer = match regnmed_db::subscription::card_for(&state.pool, company_id).await? {
        Some(card) => card.stripe_customer_id,
        None => {
            let (name, orgnumber): (String, String) =
                sqlx::query_as("select name, orgnr from company where id = $1")
                    .bind(company_id)
                    .fetch_one(&state.pool)
                    .await
                    .map_err(anyhow::Error::from)?;
            stripe
                .create_customer(&company_id.to_string(), &name, &orgnumber)
                .await?
        }
    };
    let origin = headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let path = request
        .return_path
        .unwrap_or_else(|| format!("/#/c/{company_id}/oversikt"));
    let url = format!("{origin}{path}");
    let checkout = stripe
        .create_subscription_session(&customer, &price_id, &company_id.to_string(), &url, &url)
        .await?;
    Ok(Json(json!({ "url": checkout })))
}

/// Stripe's webhook. An OPEN route (no AuthPerson) — authenticated by the
/// signature, and idempotent: the same event delivered twice changes
/// ingenting andre gangen.
pub async fn stripe_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    let Some(cfg) = &state.stripe else {
        return Err(ApiError::BadRequest(
            "kortskinnen er ikke konfigurert".into(),
        ));
    };
    let signature = headers
        .get("stripe-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let now = chrono::Utc::now().timestamp();
    if regnmed_gov::stripe::verify_webhook(&body, signature, &cfg.webhook_secret, 300, now).is_err()
    {
        return Err(ApiError::BadRequest("ugyldig webhook-signatur".into()));
    }
    let event: serde_json::Value =
        serde_json::from_slice(&body).map_err(|_| ApiError::BadRequest("ugyldig JSON".into()))?;
    let object = &event["data"]["object"];

    match event["type"].as_str().unwrap_or("") {
        "checkout.session.completed" => {
            // One Stripe account can serve several products, so sessions
            // that were never ours are delivered here too. "Not ours" has
            // to be an acknowledged no-op: a 4xx makes Stripe retry for
            // three days and then disable the endpoint over traffic we
            // were never meant to see.
            let Some(company) = object["client_reference_id"]
                .as_str()
                .and_then(|s| s.parse::<Uuid>().ok())
            else {
                return Ok(Json(json!({ "handled": "ignorert" })));
            };
            // Subscription mode carries no setup_intent — Stripe attaches
            // the card itself, and the subscription reaches us on
            // customer.subscription.created. Only the setup-mode session
            // from card_setup has a card for us to store.
            if object["mode"].as_str() == Some("subscription") {
                return Ok(Json(json!({ "handled": "abonnement_sesjon" })));
            }
            let customer = object["customer"].as_str().unwrap_or_default().to_string();
            let setup_intent = object["setup_intent"].as_str().unwrap_or_default();
            if customer.is_empty() || setup_intent.is_empty() {
                return Err(ApiError::BadRequest(
                    "sesjon uten kunde/setup_intent".into(),
                ));
            }
            let stripe = client(cfg);
            let pm = stripe.setup_intent_payment_method(setup_intent).await?;
            let (brand, last4) = stripe.payment_method_card(&pm).await.unwrap_or_default();
            regnmed_db::subscription::save_card(
                &state.pool,
                company,
                &customer,
                &pm,
                &brand,
                &last4,
            )
            .await?;
            Ok(Json(json!({ "handled": "kort_lagret" })))
        }
        kind @ ("payment_intent.succeeded" | "payment_intent.payment_failed") => {
            let Some(invoice_id) = object["metadata"]["invoice_id"]
                .as_str()
                .and_then(|s| s.parse::<Uuid>().ok())
            else {
                // Ikke vårt trekk (manuelt i dashboardet e.l.) — kvitter
                // without touching the books.
                return Ok(Json(json!({ "handled": "ignorert" })));
            };
            let drift = drift_company(&state).await?;
            let intent_id = object["id"].as_str().unwrap_or_default();
            let succeeded = kind == "payment_intent.succeeded";
            let amount = if succeeded {
                object["amount_received"].as_i64().unwrap_or(0)
            } else {
                object["amount"].as_i64().unwrap_or(0)
            };
            let detail = object["last_payment_error"]["message"].as_str();
            let new = regnmed_db::subscription::register_card_payment(
                &state.pool,
                drift,
                invoice_id,
                intent_id,
                succeeded,
                amount,
                detail,
            )
            .await?;
            Ok(Json(
                json!({ "handled": if new { "bokfort" } else { "replay" } }),
            ))
        }
        // --- Stripe Subscriptions: the abonnement paid to US ---------
        "customer.subscription.created" | "customer.subscription.updated" => {
            let sub_id = object["id"].as_str().unwrap_or_default();
            if sub_id.is_empty() {
                return Err(ApiError::BadRequest("abonnement uten id".into()));
            }
            let status = object["status"].as_str().unwrap_or("unknown");
            let cancel_at = object["cancel_at"]
                .as_i64()
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0));
            let company: Option<Uuid> = object["metadata"]["regnmed_company_id"]
                .as_str()
                .and_then(|s| s.parse().ok());
            let price = object["items"]["data"][0]["price"].clone();
            let price_id = price["id"].as_str().unwrap_or_default();
            let interval = price["recurring"]["interval"].as_str().unwrap_or("month");
            let plan = price["metadata"]["regnmed_plan"].as_str().unwrap_or("");

            if let Some(company) = company {
                let new = regnmed_db::subscription::save_stripe_subscription(
                    &state.pool,
                    company,
                    sub_id,
                    price_id,
                    plan,
                    interval,
                    status,
                    "Stripe (webhook)",
                )
                .await?;
                if new {
                    return Ok(Json(json!({ "handled": "abonnement_opprettet" })));
                }
            }
            // Already known — mirror the status. Coverage is NOT touched:
            // `past_due` at Stripe means Stripe is still retrying, and
            // locking the customer out mid-retry would take the hovedbok
            // hostage over a card that may well go through tomorrow.
            regnmed_db::subscription::oppdater_stripe_status(
                &state.pool,
                sub_id,
                status,
                cancel_at,
            )
            .await?;
            Ok(Json(json!({ "handled": "status_oppdatert" })))
        }
        "customer.subscription.deleted" => {
            let sub_id = object["id"].as_str().unwrap_or_default();
            let today = chrono::Utc::now().date_naive();
            match regnmed_db::subscription::end_stripe_subscription(&state.pool, sub_id, today)
                .await?
            {
                Some(_) => Ok(Json(json!({ "handled": "abonnement_avsluttet" }))),
                None => Ok(Json(json!({ "handled": "replay" }))),
            }
        }
        "invoice.paid" => {
            let stripe_invoice = object["id"].as_str().unwrap_or_default();
            let sub_id = invoice_subscription(object);
            if stripe_invoice.is_empty() || sub_id.is_empty() {
                // Not a subscription invoice — nothing of ours.
                return Ok(Json(json!({ "handled": "ignorert" })));
            }
            let Some(abo) =
                regnmed_db::subscription::stripe_abo_by_subscription(&state.pool, sub_id).await?
            else {
                return Ok(Json(json!({ "handled": "ukjent_abonnement" })));
            };
            let drift = drift_company(&state).await?;
            let gross = object["amount_paid"].as_i64().unwrap_or(0);
            // `invoice.payment_intent` is gone in the same API revision, so
            // the invoice id IS the dedup key now rather than a fallback.
            // That is sound: kortbetaling.stripe_invoice_id carries its own
            // unique index, so a redelivery is a no-op either way.
            let intent = object["payment_intent"].as_str().unwrap_or(stripe_invoice);
            let period = object["lines"]["data"][0]["description"]
                .as_str()
                .unwrap_or("abonnement")
                .to_string();
            let today = chrono::Utc::now().date_naive();
            let new = regnmed_db::subscription::post_stripe_payment(
                &state.pool,
                drift,
                abo.company_id,
                stripe_invoice,
                intent,
                gross,
                &abo.plan,
                &period,
                today,
            )
            .await?;
            Ok(Json(
                json!({ "handled": if new { "bokfort" } else { "replay" } }),
            ))
        }
        "invoice.payment_failed" => {
            // Logged only. Stripe's own retries chase the card, and the
            // coverage row stays open while they do — the sperre comes
            // from customer.subscription.deleted when Stripe finally
            // gives up, not from a single failed attempt.
            eprintln!(
                "Stripe-trekk feilet (abonnement {}, faktura {}) — Stripe forsøker igjen",
                invoice_subscription(object),
                object["id"].as_str().unwrap_or("?")
            );
            Ok(Json(json!({ "handled": "logget" })))
        }
        _ => Ok(Json(json!({ "handled": "ignorert" }))),
    }
}

/// Selvbetjent oppsigelse. Cancels AT PERIOD END — the customer keeps
/// what they have already paid for, and the coverage row is closed by
/// `customer.subscription.deleted` when Stripe's period actually runs
/// out. Cancelling immediately would take away access that is bought and
/// paid, which is the opposite of docs/abonnement.md §1.
pub async fn cancel_subscription(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let Some(cfg) = &state.stripe else {
        return Err(ApiError::BadRequest(
            "kortbetaling er ikke satt opp på denne installasjonen".into(),
        ));
    };
    let Some(abo) = regnmed_db::subscription::stripe_abo_for(&state.pool, company_id).await? else {
        return Err(ApiError::BadRequest(
            "selskapet har ikke et Stripe-abonnement å si opp — ta kontakt med drift".into(),
        ));
    };
    let (status, cancel_at) = client(cfg)
        .cancel_subscription_at_period_end(&abo.stripe_subscription_id)
        .await?;
    let cancel_at_dt = cancel_at.and_then(|t| chrono::DateTime::from_timestamp(t, 0));
    regnmed_db::subscription::oppdater_stripe_status(
        &state.pool,
        &abo.stripe_subscription_id,
        &status,
        cancel_at_dt,
    )
    .await?;
    Ok(Json(json!({
        "status": status,
        "gjelder_til": cancel_at_dt.map(|d| d.date_naive().to_string()),
    })))
}

/// The subscription an invoice belongs to.
///
/// Stripe MOVED this field: `invoice.subscription` is gone in newer API
/// versions (verified absent on 2026-05-27.dahlia against a live test
/// delivery) and now lives under `parent.subscription_details`. Both are
/// read, newest first, so events replayed from an older version still
/// resolve.
///
/// Reading only the old field was silent revenue loss rather than an
/// error: the branch treated a missing subscription as "not ours",
/// answered 200, and Stripe recorded a successful delivery. Nothing
/// anywhere reported a problem — the invoice simply never appeared.
fn invoice_subscription(object: &serde_json::Value) -> &str {
    object["parent"]["subscription_details"]["subscription"]
        .as_str()
        .or_else(|| object["subscription"].as_str())
        .unwrap_or_default()
}

async fn drift_company(state: &AppState) -> Result<Uuid, ApiError> {
    let Some(orgnumber) = &state.ops_orgnumber else {
        return Err(ApiError::BadRequest(
            "REGNMED_DRIFT_ORGNR er ikke satt — da vet vi verken hvilken hovedbok \
             trekket hører hjemme i eller hvilken mva-registrering prisen skal følge"
                .into(),
        ));
    };
    let id: Option<Uuid> = sqlx::query_scalar("select id from company where orgnr = $1")
        .bind(orgnumber)
        .fetch_optional(&state.pool)
        .await
        .map_err(anyhow::Error::from)?;
    id.ok_or_else(|| ApiError::BadRequest("driftsselskapet finnes ikke i databasen".into()))
}

#[cfg(test)]
mod tests {
    use super::invoice_subscription;
    use serde_json::json;

    /// Both field positions resolve. The nested one is where Stripe puts
    /// it today; the flat one has to keep working because events replayed
    /// from an older API version still carry it.
    #[test]
    fn an_invoice_names_its_subscription_in_either_position() {
        let nytt = json!({
            "id": "in_1",
            "parent": { "subscription_details": { "subscription": "sub_nytt" } }
        });
        assert_eq!(invoice_subscription(&nytt), "sub_nytt");

        let gammelt = json!({ "id": "in_2", "subscription": "sub_gammelt" });
        assert_eq!(invoice_subscription(&gammelt), "sub_gammelt");

        // An invoice with no subscription anywhere is somebody else's —
        // the caller turns an empty id into an acknowledged no-op.
        let stranger = json!({ "id": "in_3" });
        assert_eq!(invoice_subscription(&stranger), "");
    }
}

/// The public price list (no token): the listed plans and add-ons with the
/// price that applies today and the next dated change. This is what the
/// marketing site reads at build time, so the console is the one place
/// packages and prices are edited.
pub async fn pricing(State(state): State<AppState>) -> Result<Response, ApiError> {
    const TTL: std::time::Duration = std::time::Duration::from_secs(30);
    let json = |body: String| {
        (
            [
                ("cache-control", "public, max-age=300"),
                ("content-type", "application/json"),
            ],
            body,
        )
            .into_response()
    };
    if let Some((at, body)) = PRICING_CACHE.lock().unwrap().as_ref()
        && at.elapsed() < TTL
    {
        return Ok(json(body.clone()));
    }
    let today = chrono::Utc::now().date_naive();
    let all = regnmed_db::plans::public_pricing(&state.pool, today).await?;
    let (plans, addons): (Vec<_>, Vec<_>) = all.into_iter().partition(|p| p.kind == "plan");
    let body = serde_json::json!({
        "currency": "NOK",
        "vat": "excluded",
        "plans": plans,
        "addons": addons,
    });
    let body = body.to_string();
    *PRICING_CACHE.lock().unwrap() = Some((std::time::Instant::now(), body.clone()));
    Ok(json(body))
}

/// The serialized public price list, kept for a short while per process: the endpoint
/// is unauthenticated and reads the whole price table. A console edit clears it here;
/// other replicas catch up within the TTL.
static PRICING_CACHE: std::sync::Mutex<Option<(std::time::Instant, String)>> =
    std::sync::Mutex::new(None);

pub fn invalidate_pricing_cache() {
    *PRICING_CACHE.lock().unwrap() = None;
}

/// The plans a company may choose, with today's price and limits: listed packages
/// with a month price in force, plus `keep` (the company's current plan, which may
/// be grandfathered and no longer listed) so its own price stays visible. A plan
/// without its own yearly row is billed 12 x the monthly price (`price_with_vat`).
async fn choosable_plans(
    state: &AppState,
    today: chrono::NaiveDate,
    keep: Option<&str>,
) -> Result<Vec<serde_json::Value>, ApiError> {
    let plans = regnmed_db::plans::list_plans_with(&state.pool, false).await?;
    Ok(plans
        .iter()
        .filter(|p| p.kind == "plan" && (p.listed || Some(p.slug.as_str()) == keep))
        .filter_map(|p| {
            let price = |interval: &str| {
                p.prices
                    .iter()
                    .filter(|x| x.interval == interval && x.valid_from <= today)
                    .max_by_key(|x| x.valid_from)
                    .map(|x| x.price_ore_per_month)
            };
            let month = price("month")?;
            Some(json!({
                "plan": p.slug,
                "navn": p.name,
                "pris_ore_per_mnd": month,
                "pris_ore_per_ar": price("year").unwrap_or(month * 12),
                "bilag_grense": p.voucher_limit,
                "ansatte_grense": p.employee_limit,
                "integrasjoner_grense": p.integration_limit,
                "funksjoner": p.features,
                "fremhevet": p.featured,
            }))
        })
        .collect())
}

#[derive(Deserialize)]
pub struct ChangeRequest {
    plan: String,
}

/// Switches an invoiced company to another package: an upgrade from today (the
/// month's price difference invoiced if the month is already billed), a
/// downgrade from the first of next month, and never to a package the company
/// does not fit (employees, integrations). A card
/// (Stripe) subscription is changed by support for now: Stripe owns its
/// renewal, so a switch there is a price change on the Stripe subscription.
pub async fn change_plan(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Json(request): Json<ChangeRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    crate::access::refuse_if_closed(&state, company_id).await?;
    let today = chrono::Utc::now().date_naive();
    if !choosable_plans(&state, today, None)
        .await?
        .iter()
        .any(|p| p["plan"] == request.plan.as_str())
    {
        return Err(ApiError::BadRequest("planen kan ikke velges".into()));
    }
    if regnmed_db::subscription::stripe_abo_for(&state.pool, company_id)
        .await?
        .is_some()
    {
        return Err(ApiError::BadRequest(
            "abonnementet betales med kort; ta kontakt med oss for å bytte pakke".into(),
        ));
    }
    refuse_if_firm_pays(&state, company_id).await?;
    let Some(current) = regnmed_db::plans::plan_for_company(&state.pool, company_id).await? else {
        return Err(ApiError::BadRequest(
            "selskapet har ikke et aktivt abonnement ennå; velg pakke når du starter abonnementet"
                .into(),
        ));
    };
    if current.slug == request.plan {
        return Err(ApiError::BadRequest(
            "selskapet er allerede på denne pakken".into(),
        ));
    }
    if let Some(why) = regnmed_db::plans::fits(
        &state.pool,
        company_id,
        &request.plan,
        regnmed_core::fiscal_year::of(today),
    )
    .await?
    {
        return Err(ApiError::BadRequest(why));
    }
    let name = person.display();
    // The ops company is only needed when an upgrade lands in a month that is
    // already invoiced; the db function says so if it is missing then.
    let drift = drift_company(&state).await.ok();
    let change = regnmed_db::subscription::change_plan(
        &state.pool,
        drift,
        company_id,
        &current.slug,
        &request.plan,
        today,
        &format!(
            "pakkebytte {} -> {} i portalen av {name}",
            current.slug, request.plan
        ),
        name,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "plan": request.plan,
        "fra": change.from.to_string(),
        "fakturanr_prisforskjell": change.invoice_no,
    })))
}

/// A firm pays (#423): the company neither starts its own subscription nor
/// changes plan until it takes payment back, since a mid-month upgrade
/// would invoice the difference to the wrong payer.
async fn refuse_if_firm_pays(state: &AppState, company_id: Uuid) -> Result<(), ApiError> {
    if regnmed_db::firm_billing::firm_pays(&state.pool, company_id).await? {
        return Err(ApiError::BadRequest(
            "byrået betaler for abonnementet. Ta betalingen tilbake først, eller be byrået bytte pakke"
                .into(),
        ));
    }
    Ok(())
}

/// The client takes the subscription back from the firm that pays for it
/// (#423). It keeps its coverage and plan, and is billed itself from the
/// next 1st: taking it back is agreeing to pay.
pub async fn take_payment_back(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::CompanyAdmin).await?;
    let today = chrono::Utc::now().date_naive();
    let name = person.display();
    let Some(from) = regnmed_db::firm_billing::release(
        &state.pool,
        company_id,
        None,
        regnmed_db::firm_billing::Release::Client,
        today,
        &format!("selskapet ({name})"),
    )
    .await?
    else {
        return Err(ApiError::BadRequest(
            "ingen byrå betaler for abonnementet".into(),
        ));
    };
    Ok(Json(json!({ "betaler_selv_fra": from.to_string() })))
}

// ---------------------------------------------------------------------
// The firm's side (#423): pay for clients, one invoice a month.
// ---------------------------------------------------------------------

/// The firm's clients the caller works with and who pays for each, plus
/// where the firm's invoice goes. Members see it; changes are firm-admin territory.
pub async fn firm_billing(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !regnmed_db::is_firm_member(&state.pool, person.person_id, firm_id).await? {
        return Err(ApiError::NotFound);
    }
    let today = chrono::Utc::now().date_naive();
    let contact = regnmed_db::firm_billing::billing_contact(&state.pool, firm_id).await?;
    let mine: std::collections::HashSet<Uuid> =
        regnmed_db::firm_clients(&state.pool, firm_id, person.person_id)
            .await?
            .into_iter()
            .map(|e| e.company_id)
            .collect();
    let mut clients = regnmed_db::firm_billing::clients(&state.pool, firm_id, today).await?;
    clients.retain(|c| mine.contains(&c.company_id));
    let mut rows = Vec::with_capacity(clients.len());
    for c in &clients {
        let status = regnmed_db::subscription::status_for(&state.pool, c.company_id).await?;
        rows.push(json!({
            "company_id": c.company_id,
            "navn": c.name,
            "orgnr": c.orgnumber,
            "plan": c.plan,
            "status": status.slug(),
            "kort": c.card,
            "betaler": c.payer.as_ref().map(|p| json!({
                "vi": p.firm_id == firm_id,
                "byra": p.firm_name,
                "fra": p.valid_from.to_string(),
                "til": p.valid_to.map(|d| d.to_string()),
            })),
        }));
    }
    Ok(Json(json!({
        "epost": contact.email,
        "adresse": contact.address,
        "admin": regnmed_db::firm_members::is_firm_admin(&state.pool, person.person_id, firm_id)
            .await?,
        "planer": choosable_plans(&state, today, None).await?,
        "klienter": rows,
    })))
}

#[derive(Deserialize)]
pub struct BillingContactRequest {
    #[serde(rename = "epost")]
    email: Option<String>,
    #[serde(rename = "adresse")]
    address: Option<String>,
}

pub async fn set_firm_billing(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(firm_id): Path<Uuid>,
    Json(request): Json<BillingContactRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    crate::firm_members::require_firm_admin(&state, person.person_id, firm_id).await?;
    regnmed_db::firm_billing::set_billing_contact(
        &state.pool,
        firm_id,
        &regnmed_db::firm_billing::BillingContact {
            email: request.email,
            address: request.address,
        },
    )
    .await
    .map_err(ApiError::domain)?;
    let contact = regnmed_db::firm_billing::billing_contact(&state.pool, firm_id).await?;
    Ok(Json(
        json!({ "epost": contact.email, "adresse": contact.address }),
    ))
}

#[derive(Deserialize)]
pub struct TakeOverRequest {
    /// Only for a client without a subscription; one that has one keeps its plan.
    #[serde(default)]
    plan: Option<String>,
}

/// The firm starts paying for a client it has an active engagement with.
pub async fn take_over(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, company_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<TakeOverRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    crate::firm_members::require_firm_admin(&state, person.person_id, firm_id).await?;
    crate::access::refuse_if_closed(&state, company_id).await?;
    let today = chrono::Utc::now().date_naive();
    // The invoice cannot be issued without these, so they are asked for
    // before the firm takes on anything.
    let contact = regnmed_db::firm_billing::billing_contact(&state.pool, firm_id).await?;
    if contact.email.is_none() || contact.address.is_none() {
        return Err(ApiError::BadRequest(
            "fyll ut fakturaadresse og e-post for byrået først".into(),
        ));
    }
    if let Some(plan) = &request.plan {
        if !choosable_plans(&state, today, None)
            .await?
            .iter()
            .any(|p| p["plan"] == plan.as_str())
        {
            return Err(ApiError::BadRequest("planen kan ikke velges".into()));
        }
        if let Some(why) = regnmed_db::plans::fits(
            &state.pool,
            company_id,
            plan,
            regnmed_core::fiscal_year::of(today),
        )
        .await?
        {
            return Err(ApiError::BadRequest(why));
        }
    }
    let name = person.display();
    let from = regnmed_db::firm_billing::take_over(
        &state.pool,
        firm_id,
        company_id,
        request.plan.as_deref(),
        today,
        name,
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!({ "fra": from.to_string() })))
}

/// The firm stops paying for a client. The client keeps access: its
/// coverage runs to the end of the month the firm paid for, then the
/// ordinary grace period, and it can start its own subscription any time.
pub async fn let_go(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((firm_id, company_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    crate::firm_members::require_firm_admin(&state, person.person_id, firm_id).await?;
    let today = chrono::Utc::now().date_naive();
    let name = person.display();
    let Some(to) = regnmed_db::firm_billing::release(
        &state.pool,
        company_id,
        Some(firm_id),
        regnmed_db::firm_billing::Release::Firm,
        today,
        &format!("byrået ({name})"),
    )
    .await?
    else {
        return Err(ApiError::NotFound);
    };
    Ok(Json(json!({ "til": to.to_string() })))
}
