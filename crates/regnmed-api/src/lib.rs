//! HTTP API for regnmed. Library crate so integration tests can build the
//! router; the `regnmed-api` binary is a thin wrapper (src/main.rs).

pub mod access;
pub mod accrual;
pub mod agent_task;
pub mod altinn;
pub mod anchor;
pub mod anchor_thread;
pub mod annual_accounts;
pub mod annual_statement;
pub mod approval;
pub mod asset;
pub mod auth;
pub mod auto_reminders;
pub mod balance_documentation;
pub mod bank;
pub mod bank_feed;
pub mod budget;
pub mod bulk_invoice;
pub mod cards;
pub mod cash_register;
pub mod chart_of_accounts;
pub mod chat;
pub mod chat_group;
pub mod client_invitation;
pub mod contractor_payments;
pub mod control_submission;
pub mod currency;
pub mod deadlines;
pub mod dimension;
pub mod dispatch;
pub mod email;
pub mod engagement;
pub mod expenses;
pub mod firm_members;
pub mod garnishment;
pub mod herding;
pub mod inbox;
pub mod integration;
pub mod invoice;
pub mod invoice_template;
pub mod jobs;
pub mod mailq;
pub mod mailq_in;
pub mod marketplace;
pub mod mcp;
pub mod members;
pub mod migration;
pub mod ocr;
pub mod offboarding;
pub mod owner_equity;
pub mod payments;
pub mod payroll;
pub mod pension;
pub mod peppol;
pub mod period;
pub mod platform;
pub mod portal;
pub mod product;
pub mod reminders;
pub mod reports;
pub mod roles;
pub mod sales_document;
pub mod schedule;
pub mod settings;
pub mod share_register;
pub mod sick_pay;
pub mod subledger;
pub mod subscription;
pub mod support_access;
pub mod tax_card;
pub mod tax_return;
pub mod terms;
pub mod timesheet;
pub mod vat_filing;
pub mod web;
pub mod year_end;

use std::sync::Arc;

use axum::response::{IntoResponse, Response};
use axum::{Json, Router, extract::State, routing::get};
use serde_json::json;

use auth::{ApiError, AuthPerson, Verifier};

#[derive(Clone)]
pub struct AppState {
    pub pool: sqlx::PgPool,
    pub verifier: Arc<Verifier>,
    /// The outbound-mail rail (regnid's JetStream stream); None when
    /// NATS_URL is not configured — send endpoints then say so.
    pub mailq: Option<async_nats::jetstream::Context>,
    /// Per-integration rate limiting (docs/integrations.md, #45).
    pub rate: Arc<auth::RateLimiter>,
    /// The card rail (#74, docs/abonnement.md §5); None when
    /// STRIPE_SECRET_KEY/STRIPE_WEBHOOK_SECRET are unset — the endpoints
    /// then say so instead of pretending.
    pub stripe: Option<StripeCfg>,
    /// Driftsselskapets orgnr (REGNMED_DRIFT_ORGNR) — hovedboken
    /// abonnementstrekkene bokføres i.
    pub ops_orgnumber: Option<String>,
    /// The portal's public URL (PORTAL_BASE_URL), used for the link in
    /// the invitation mail (#66). Deliberately configuration and never
    /// the request's Host header: a mail we send must not be addressable
    /// by whoever made the request.
    pub portal_base: Option<String>,
    /// Where Glugg meetings are held (GLUGG_URL, e.g. https://meet.glugg.no).
    /// None hides «Start møte» and the endpoints say so (docs/meldinger.md §12).
    pub glugg_url: Option<String>,
    /// Seals the customer's own LLM key at rest (AGENT_SEALING_KEY, 64 hex
    /// characters — docs/agent.md §8). None when it is unset, and then
    /// the hosted-agent endpoints say so rather than storing a key we
    /// cannot protect. It is configuration on the process, never a row:
    /// the database holds ciphertext and nothing in it can open that.
    pub sealing_key: Option<regnmed_core::secret::SealingKey>,
    /// Lets the portal create an agent's OIDC identity instead of
    /// asking the customer to run a CLI command (docs/agent.md §8.6).
    /// None when it is unconfigured, and then the agent form says a
    /// client_id is needed — the old path still works, it just is not
    /// the only one.
    pub regnid: Option<RegnidCfg>,
    /// The a-melding rail (docs/lonn.md, «Innsendingssporet»): systembruker
    /// tokens from Maskinporten and Skatteetatens client. None when
    /// MASKINPORTEN_* is unset — the submit endpoint then says so.
    pub amelding: Option<Arc<AmeldingRail>>,
    /// The aksjonærregisteroppgave rail (docs/aksjonaer.md, «Innsending»):
    /// the same Maskinporten client with the RF-1086 scope. None when
    /// MASKINPORTEN_* is unset.
    pub shareholder_return: Option<Arc<ShareholderReturnRail>>,
    /// Skattekort til arbeidsgiver (docs/lonn.md). None when
    /// MASKINPORTEN_* is unset.
    pub tax_card: Option<Arc<TaxCardRail>>,
    /// Trekkpålegg from Skatteetaten (docs/trekkpalegg.md §2). None when
    /// MASKINPORTEN_* is unset.
    pub garnishment: Option<Arc<regnmed_db::garnishment::Rail>>,
    /// Nav's sykepenger API (docs/inntektsmelding.md). None when
    /// MASKINPORTEN_* is unset.
    pub sick_pay: Option<Arc<regnmed_db::sick_pay::Rail>>,
    /// Skatteetaten's Frister API (docs/frister.md); None without Maskinporten.
    pub deadlines: Option<Arc<regnmed_db::deadlines::Rail>>,
    /// Payments to self-employed people (docs/selvstendig.md). None when
    /// MASKINPORTEN_* is unset.
    pub contractor_payments: Option<Arc<regnmed_db::contractor_payments::Rail>>,
    /// SAF-T delivered in a control (docs/saft/README.md). None when
    /// MASKINPORTEN_* is unset.
    pub control_submission: Option<Arc<regnmed_db::control_submission::Rail>>,
    /// Direct bank connection (docs/bank.md tier 2): the configured providers,
    /// in priority order. None when there is none — the portal then shows no
    /// bank-connection card at all.
    pub bank_feed: Option<Arc<regnmed_gov::bankfeed::Providers>>,
    /// Signs Recommand's webhooks (RECOMMAND_WEBHOOK_SECRET). The API holds
    /// nothing else of the Peppol rail: workers make every provider call.
    pub peppol_webhook_secret: Option<String>,
    /// Requests for Altinn system users. None when MASKINPORTEN_* is unset.
    pub system_user: Option<Arc<SystemUserRail>>,
    /// The person's sign-in for filing an mva-melding (docs/mva.md). The
    /// API only signs them in; workers make every call to Altinn.
    pub idporten: Option<Arc<IdportenRail>>,
}

pub struct IdportenRail {
    pub client: regnmed_gov::idporten::IdportenClient,
    /// Seals the person's token before it is stored (IDPORTEN_SEALING_KEY).
    pub key: regnmed_core::secret::SealingKey,
    /// Set only without a job queue, when the API runs jobs itself.
    pub local_worker: Option<Arc<regnmed_db::vat_filing::Rail>>,
    /// Filing the årsregnskap (docs/aarsregnskap.md); None while
    /// `AARSREGNSKAP_APP_URL` is unset. Also the local worker's rail.
    pub annual_accounts: Option<Arc<regnmed_db::annual_accounts_filing::Rail>>,
    /// Filing the skattemelding (docs/skattemelding.md); None while
    /// `SKATTEMELDING_APP_URL` is unset. Also the local worker's rail.
    pub tax_return: Option<Arc<regnmed_db::tax_return_filing::Rail>>,
}

pub struct SystemUserRail {
    pub tokens: regnmed_gov::maskinporten::TokenProvider,
    pub client: regnmed_gov::altinn_system_user::SystemUserClient,
    /// Carries `altinn_system_user::CLIENTS_SCOPE`, for asking Altinn which
    /// clients a firm delegated to its client system user.
    pub client_tokens: regnmed_gov::maskinporten::TokenProvider,
    pub clients: regnmed_gov::altinn_system_user::ClientsLister,
}

pub struct TaxCardRail {
    pub tokens: regnmed_gov::maskinporten::TokenProvider,
    pub client: regnmed_gov::tax_card::TaxCardClient,
}

pub struct ShareholderReturnRail {
    pub tokens: regnmed_gov::maskinporten::TokenProvider,
    pub client: regnmed_gov::shareholder_return::ShareholderReturnClient,
    pub events: regnmed_gov::altinn_events::EventsClient,
    /// ALTINN_EVENTS_ENDPOINT, as for the a-melding. None: the answer is
    /// fetched with the button.
    pub events_endpoint: Option<String>,
}

pub struct AmeldingRail {
    pub tokens: regnmed_gov::maskinporten::TokenProvider,
    pub client: regnmed_gov::amelding::AmeldingClient,
    pub events: regnmed_gov::altinn_events::EventsClient,
    /// Our public webhook (ALTINN_EVENTS_ENDPOINT, e.g.
    /// `https://api.test.regnmed.no/webhooks/altinn`). None: no subscriptions,
    /// and the feedback is fetched with the button.
    pub events_endpoint: Option<String>,
}

/// regnmed's own credentials at the IdP, for provisioning agent
/// identities. Both or neither: half of this is a mistake, not a mode.
#[derive(Clone)]
pub struct RegnidCfg {
    pub client_id: String,
    pub client_secret: String,
    /// Overridable so tests can point at a mock; defaults to the
    /// configured OIDC issuer, which is the same service.
    pub base_url: Option<String>,
}

#[derive(Clone)]
pub struct StripeCfg {
    pub secret_key: String,
    pub webhook_secret: String,
    /// Overridable base URL so tests can point at a mock.
    pub api_base: Option<String>,
}

pub fn router(state: AppState) -> Router {
    let mcp = state.clone();
    let api = Router::new()
        .route("/", get(portal::index))
        .route("/callback", get(portal::index))
        .route("/mva-godkjenning", get(portal::index))
        .route("/assets/{*path}", get(portal::asset))
        .route("/manifest.webmanifest", get(portal::manifest))
        .route("/sw.js", get(portal::service_worker))
        .route("/icon-192.png", get(portal::icon_192))
        .route("/icon-512.png", get(portal::icon_512))
        // /ny var portalens adresse mens migreringen pågikk (#76).
        .route("/ny", get(portal::ny_redirect))
        .route("/portal-config", get(portal::portal_config))
        .route("/terms", get(terms::current))
        .route("/vilkar", get(terms::page))
        .route("/vilkar/{version}", get(terms::version_page))
        .route("/terms/versions", get(terms::list_versions))
        .route("/auth/token", axum::routing::post(portal::token_exchange))
        .route("/auth/refresh", axum::routing::post(portal::token_refresh))
        .route("/auth/logout", axum::routing::post(portal::auth_logout))
        .route("/auth/device", axum::routing::post(portal::device_start))
        .route(
            "/auth/device/poll",
            axum::routing::post(portal::device_poll),
        )
        .route("/health", get(health))
        // Public by design: one bit, no job names (docs/deploy.md).
        .route("/job-health", get(job_health))
        .route("/me", get(me))
        .route("/notifications", get(chat::notifications))
        // An agent reads a page on the platform's domain list (docs/agent.md).
        .route("/web", get(web::fetch))
        // Public by design: root hashes only — every independent copy of
        // a root is one more witness a database rewrite cannot reach.
        .route("/anchors", get(anchor::list_anchors))
        // Public by design: what is for sale and at what price.
        .route("/pricing", get(subscription::pricing))
        .route(
            "/companies/{company_id}/anchors",
            get(anchor::company_anchors),
        )
        .route(
            "/companies/{company_id}/anchors/verify",
            get(anchor::verify_anchors),
        )
        .route(
            "/registry/enheter/{orgnumber}",
            get(marketplace::registry_preview),
        )
        .route(
            "/companies",
            axum::routing::post(marketplace::onboard_company),
        )
        .route("/firms", axum::routing::post(marketplace::create_firm))
        .route(
            "/companies/{company_id}/import/saft",
            axum::routing::post(marketplace::import_saft),
        )
        .route(
            "/companies/{company_id}/import/saft/analyze",
            axum::routing::post(marketplace::analyze_saft),
        )
        // Background jobs (docs/jobs.md): 202 at once, the work runs in
        // `regnmed work`.
        .route(
            "/companies/{company_id}/jobs/saft-import",
            axum::routing::post(jobs::create_saft_import),
        )
        .route(
            "/companies/{company_id}/jobs/audit-report",
            axum::routing::post(jobs::create_audit_report),
        )
        .route("/companies/{company_id}/jobs/{job_id}", get(jobs::get))
        .route(
            "/companies/{company_id}/import/saft/log",
            axum::routing::get(marketplace::saft_import_log),
        )
        .route(
            "/companies/{company_id}/import/contacts",
            axum::routing::post(migration::import_contacts),
        )
        .route(
            "/companies/{company_id}/import/products",
            axum::routing::post(migration::import_products),
        )
        .route(
            "/companies/{company_id}/import/open-items",
            axum::routing::post(migration::import_open_items),
        )
        .route(
            "/companies/{company_id}/opening-balance",
            axum::routing::post(marketplace::opening_balance),
        )
        .route(
            "/companies/{company_id}/integrations",
            get(integration::list).post(integration::grant),
        )
        .route(
            "/companies/{company_id}/integrations/personal-agents",
            axum::routing::put(integration::set_personal_agents),
        )
        .route(
            "/companies/{company_id}/integrations/log",
            get(integration::log),
        )
        // One call creates the whole agent — identity included
        // (docs/agent.md §8.6). `POST /integrations` above still takes
        // an existing client_id, for an agent the customer runs
        // themselves.
        .route(
            "/companies/{company_id}/agents",
            axum::routing::post(integration::create_agent),
        )
        // Oppgaver til en agent (#103): the owner says what to do, the
        // agent reports back, and the trail outlives the chat it was
        // asked in.
        // Meldinger (docs/meldinger.md): one-to-one conversations between
        // people who work together; who reaches whom is computed from
        // membership, engagement and grants on every call.
        .route("/chat/contacts", get(chat::contacts))
        .route(
            "/chat/conversations",
            get(chat::conversations).post(chat::open),
        )
        .route("/chat/conversations/{conversation_id}", get(chat::messages))
        .route(
            "/chat/conversations/{conversation_id}/messages",
            axum::routing::post(chat::post),
        )
        .route(
            "/chat/conversations/{conversation_id}/read",
            axum::routing::post(chat::read),
        )
        .route(
            "/chat/conversations/{conversation_id}/restart",
            axum::routing::post(chat::restart),
        )
        .route(
            "/chat/conversations/{conversation_id}/meeting",
            axum::routing::post(chat::start_meeting),
        )
        // Groups (#250): one company per group, the same reach rules.
        .route(
            "/chat/groups",
            get(chat_group::list).post(chat_group::create),
        )
        .route("/chat/groups/{conversation_id}", get(chat_group::messages))
        .route(
            "/chat/groups/{conversation_id}/messages",
            axum::routing::post(chat_group::post),
        )
        .route(
            "/chat/groups/{conversation_id}/members",
            axum::routing::post(chat_group::add_members),
        )
        .route(
            "/chat/groups/{conversation_id}/leave",
            axum::routing::post(chat_group::leave),
        )
        .route(
            "/chat/groups/{conversation_id}/archive",
            axum::routing::post(chat_group::archive),
        )
        .route(
            "/chat/groups/{conversation_id}/read",
            axum::routing::post(chat_group::read),
        )
        .route(
            "/chat/groups/{conversation_id}/meeting",
            axum::routing::post(chat_group::start_meeting),
        )
        .route("/chat/unread", get(chat::unread))
        .route(
            "/chat/settings",
            get(chat::settings).put(chat::update_settings),
        )
        .route("/chat/read-all", axum::routing::post(chat::read_all))
        .route("/chat/stream", get(chat::stream))
        .route("/firms/{firm_id}/contacts", get(chat::firm_contacts))
        .route("/firms/{firm_id}/chat/queue", get(chat::firm_queue))
        .route(
            "/firms/{firm_id}/engagements/{engagement_id}/contacts",
            axum::routing::put(chat::set_firm_contacts),
        )
        .route(
            "/companies/{company_id}/agent/oppgaver",
            get(agent_task::list).post(agent_task::create),
        )
        .route(
            "/companies/{company_id}/agent/oppgaver/{task_id}",
            get(agent_task::hent),
        )
        .route(
            "/companies/{company_id}/agent/oppgaver/{task_id}/svar",
            axum::routing::post(agent_task::answer),
        )
        .route(
            "/companies/{company_id}/agent/oppgaver/{task_id}/samtale",
            get(agent_task::room),
        )
        .route(
            "/companies/{company_id}/integrations/{integration_id}",
            axum::routing::put(integration::endre),
        )
        // Vertsagent: kundens egen LLM-leverandør (docs/agent.md §8).
        // Nøkkelen går inn forseglet og har ingen vei ut herfra.
        .route(
            "/companies/{company_id}/integrations/{integration_id}/llm",
            get(integration::llm)
                .put(integration::sett_llm)
                .delete(integration::fjern_llm),
        )
        .route(
            "/companies/{company_id}/integrations/{integration_id}/rolle",
            axum::routing::put(integration::role),
        )
        .route(
            "/companies/{company_id}/integrations/{integration_id}/revoke",
            axum::routing::post(integration::revoke),
        )
        .route("/directory/firms", get(engagement::directory))
        .route("/firms/mine", get(engagement::my_firms))
        .route("/firms/{firm_id}/requests", get(engagement::firm_requests))
        .route(
            "/firms/{firm_id}/requests/{request_id}/decision",
            axum::routing::post(engagement::decide_request),
        )
        .route("/firms/{firm_id}/clients", get(engagement::firm_clients))
        .route(
            "/firms/{firm_id}/clients/work",
            get(engagement::firm_client_work),
        )
        .route(
            "/firms/{firm_id}/client-invitations",
            get(client_invitation::list).post(client_invitation::invite),
        )
        .route(
            "/firms/{firm_id}/client-invitations/{invitation_id}/revoke",
            axum::routing::post(client_invitation::revoke),
        )
        .route(
            "/firms/{firm_id}/client-invitations/{invitation_id}/resend",
            axum::routing::post(client_invitation::resend),
        )
        .route(
            "/client-invitations/{invitation_id}/accept",
            axum::routing::post(client_invitation::accept),
        )
        .route(
            "/client-invitations/{invitation_id}/decline",
            axum::routing::post(client_invitation::decline),
        )
        .route(
            "/firms/{firm_id}/platform-access",
            get(platform::firm_platform_access),
        )
        .route("/firms/{firm_id}/access", get(firm_members::list_access))
        .route(
            "/firms/{firm_id}/access/history",
            get(firm_members::access_history),
        )
        .route(
            "/firms/{firm_id}/access/{person_id}",
            axum::routing::put(firm_members::set_role).delete(firm_members::revoke_access),
        )
        .route(
            "/firms/{firm_id}/access/{person_id}/clients",
            axum::routing::put(firm_members::set_clients),
        )
        .route(
            "/firms/{firm_id}/access/{person_id}/restore",
            axum::routing::post(firm_members::restore_access),
        )
        .route(
            "/firms/{firm_id}/invitations",
            get(firm_members::list_invitations).post(firm_members::invite),
        )
        .route(
            "/firms/{firm_id}/invitations/{invitation_id}",
            axum::routing::delete(firm_members::revoke_invitation),
        )
        .route(
            "/firms/{firm_id}/invitations/{invitation_id}/resend",
            axum::routing::post(firm_members::resend_invitation),
        )
        .route(
            "/companies/{company_id}/engagements",
            get(engagement::company_engagements),
        )
        .route(
            "/companies/{company_id}/engagement-requests",
            get(engagement::company_requests).post(engagement::request_engagement),
        )
        .route(
            "/companies/{company_id}/engagement-requests/{request_id}/withdraw",
            axum::routing::post(engagement::withdraw_request),
        )
        .route(
            "/companies/{company_id}/engagements/{engagement_id}/end",
            axum::routing::post(engagement::end_engagement),
        )
        .route(
            "/companies/{company_id}/engagements/{engagement_id}/role",
            axum::routing::put(engagement::change_engagement_role),
        )
        .route(
            "/companies/{company_id}/reports/mva",
            get(reports::vat_report),
        )
        .route(
            "/companies/{company_id}/mva/terminordning",
            get(reports::period_scheme).post(reports::set_period_scheme),
        )
        .route(
            "/companies/{company_id}/reports/mva/postings",
            get(reports::vat_postings),
        )
        .route(
            "/companies/{company_id}/vat-filings",
            get(vat_filing::list).post(vat_filing::create),
        )
        .route(
            "/companies/{company_id}/vat-filings/{filing_id}",
            get(vat_filing::detail),
        )
        .route(
            "/companies/{company_id}/vat-filings/{filing_id}/authorize",
            axum::routing::post(vat_filing::authorize),
        )
        .route(
            "/companies/{company_id}/vat-filings/{filing_id}/approve",
            axum::routing::post(vat_filing::approve),
        )
        .route(
            "/companies/{company_id}/vat-filings/{filing_id}/abandon",
            axum::routing::post(vat_filing::abandon),
        )
        .route(
            "/companies/{company_id}/vat-filings/{filing_id}/close-unresolved",
            axum::routing::post(vat_filing::close_unresolved),
        )
        .route(
            "/companies/{company_id}/vat-filings/{filing_id}/documents/{data_type}",
            get(vat_filing::document),
        )
        .route(
            "/companies/{company_id}/reports/mva-melding",
            get(reports::vat_return),
        )
        .route(
            "/companies/{company_id}/closure",
            get(offboarding::closure).post(offboarding::set_closure),
        )
        .route(
            "/companies/{company_id}/export",
            get(offboarding::export),
        )
        .route(
            "/companies/{company_id}/exports",
            get(offboarding::exports),
        )
        .route(
            "/companies/{company_id}/reports/saft",
            get(reports::saft_export),
        )
        .route(
            "/companies/{company_id}/reports/saldobalanse",
            get(reports::trial_balance),
        )
        .route(
            "/companies/{company_id}/reports/kontospesifikasjon",
            get(reports::account_specification),
        )
        .route(
            "/companies/{company_id}/reports/bokforingsspesifikasjon",
            get(reports::posting_specification),
        )
        .route(
            "/companies/{company_id}/reports/kundespesifikasjon",
            get(reports::customer_specification),
        )
        .route(
            "/companies/{company_id}/reports/leverandorspesifikasjon",
            get(reports::supplier_specification),
        )
        .route(
            "/companies/{company_id}/reports/resultat",
            get(reports::result),
        )
        .route(
            "/companies/{company_id}/reports/balanse",
            get(reports::balance_sheet),
        )
        .route(
            "/companies/{company_id}/reports/egenkapital",
            get(owner_equity::report),
        )
        .route(
            "/companies/{company_id}/reports/arsregnskap",
            get(annual_accounts::annual_accounts),
        )
        .route(
            "/companies/{company_id}/reports/arsregnskap/noter",
            get(annual_accounts::notes).put(annual_accounts::save_notes),
        )
        .route(
            "/companies/{company_id}/annual-accounts-filings",
            get(annual_accounts::list).post(annual_accounts::create),
        )
        .route(
            "/companies/{company_id}/annual-accounts-filings/{filing_id}",
            get(annual_accounts::detail),
        )
        .route(
            "/companies/{company_id}/annual-accounts-filings/{filing_id}/authorize",
            axum::routing::post(annual_accounts::authorize),
        )
        .route(
            "/companies/{company_id}/annual-accounts-filings/{filing_id}/approve",
            axum::routing::post(annual_accounts::approve),
        )
        .route(
            "/companies/{company_id}/annual-accounts-filings/{filing_id}/abandon",
            axum::routing::post(annual_accounts::abandon),
        )
        .route(
            "/companies/{company_id}/annual-accounts-filings/{filing_id}/close-unresolved",
            axum::routing::post(annual_accounts::close_unresolved),
        )
        .route(
            "/companies/{company_id}/annual-accounts-filings/{filing_id}/files/{name}",
            get(annual_accounts::file),
        )
        .route(
            "/companies/{company_id}/reports/skattemelding",
            get(tax_return::tax_return),
        )
        .route(
            "/companies/{company_id}/tax-return-filings",
            get(tax_return::list).post(tax_return::create),
        )
        .route(
            "/companies/{company_id}/tax-return-filings/{filing_id}",
            get(tax_return::detail),
        )
        .route(
            "/companies/{company_id}/tax-return-filings/{filing_id}/authorize",
            axum::routing::post(tax_return::authorize),
        )
        .route(
            "/companies/{company_id}/tax-return-filings/{filing_id}/approve",
            axum::routing::post(tax_return::approve),
        )
        .route(
            "/companies/{company_id}/tax-return-filings/{filing_id}/abandon",
            axum::routing::post(tax_return::abandon),
        )
        .route(
            "/companies/{company_id}/tax-return-filings/{filing_id}/close-unresolved",
            axum::routing::post(tax_return::close_unresolved),
        )
        .route(
            "/companies/{company_id}/tax-return-filings/{filing_id}/files/{name}",
            get(tax_return::file),
        )
        .route(
            "/companies/{company_id}/reports/revisjon",
            get(reports::audit),
        )
        .route(
            "/companies/{company_id}/reports/prosjekt",
            get(reports::project_profitability),
        )
        .route(
            "/companies/{company_id}/reports/nokkeltall",
            get(reports::key_figures),
        )
        .route(
            "/companies/{company_id}/reports/avvik",
            get(budget::variance),
        )
        .route(
            "/companies/{company_id}/budgets",
            get(budget::list_budgets).post(budget::create_budget),
        )
        .route(
            "/companies/{company_id}/budgets/{budget_id}",
            get(budget::get_budget).delete(budget::delete_budget),
        )
        .route(
            "/companies/{company_id}/budgets/{budget_id}/lines",
            axum::routing::put(budget::set_lines),
        )
        .route(
            "/companies/{company_id}/budgets/{budget_id}/fastsett",
            axum::routing::post(budget::fastsett),
        )
        .route(
            "/companies/{company_id}/bank/statements",
            axum::routing::post(bank::import_statement),
        )
        .route("/companies/{company_id}/bank/accounts", get(bank::accounts))
        .route("/companies/{company_id}/schedules", get(schedule::list))
        .route(
            "/companies/{company_id}/schedules/{kind}",
            axum::routing::put(schedule::set),
        )
        .route("/companies/{company_id}/bank/feed", get(bank_feed::status))
        .route("/companies/{company_id}/bank/feed/banks", get(bank_feed::banks))
        .route(
            "/companies/{company_id}/bank/feed/connect",
            axum::routing::post(bank_feed::connect),
        )
        .route(
            "/companies/{company_id}/bank/feed/complete",
            axum::routing::post(bank_feed::complete),
        )
        .route(
            "/companies/{company_id}/bank/feed/{connection_id}/sync",
            axum::routing::post(bank_feed::sync),
        )
        .route(
            "/companies/{company_id}/bank/feed/{connection_id}/end",
            axum::routing::post(bank_feed::end),
        )
        // Open: where the bank sends the browser back. It only forwards the
        // parameters to the portal; the signed-in user completes it.
        .route("/bank/callback", get(bank_feed::callback))
        .route(
            "/companies/{company_id}/bank/reconciliation",
            get(bank::reconciliation),
        )
        .route(
            "/companies/{company_id}/bank/entries",
            get(bank::search_entries),
        )
        .route(
            "/companies/{company_id}/bank/transactions/{bank_transaction_id}/post",
            axum::routing::post(bank::post_line),
        )
        .route(
            "/companies/{company_id}/bank/transactions/{bank_transaction_id}/payout-report",
            axum::routing::post(bank::read_payout_report),
        )
        .route(
            "/companies/{company_id}/bank/transactions/{bank_transaction_id}/settle-invoice",
            axum::routing::post(bank::settle_invoice),
        )
        .route(
            "/companies/{company_id}/bank/matches",
            axum::routing::post(bank::create_match),
        )
        .route(
            "/companies/{company_id}/bank/matches/{bank_transaction_id}",
            axum::routing::delete(bank::delete_match),
        )
        .route(
            "/companies/{company_id}/ocr/files",
            axum::routing::post(ocr::import_file),
        )
        .route(
            "/companies/{company_id}/ocr/payments",
            get(ocr::list_payments),
        )
        .route(
            "/companies/{company_id}/dimensions",
            get(dimension::list).post(dimension::create),
        )
        .route(
            "/companies/{company_id}/dimensions/{kind}/{code}",
            axum::routing::put(dimension::update),
        )
        .route(
            "/companies/{company_id}/dimensions/prosjekt/{code}/satser",
            get(dimension::list_satser).post(dimension::set_sats),
        )
        .route(
            "/companies/{company_id}/parties",
            get(subledger::list_parties).post(subledger::create_party),
        )
        .route(
            "/companies/{company_id}/parties/{party_id}",
            get(subledger::get_party),
        )
        .route(
            "/companies/{company_id}/parties/{party_id}/items",
            get(subledger::party_items),
        )
        .route(
            "/companies/{company_id}/parties/{party_id}/advances",
            axum::routing::post(subledger::register_advance),
        )
        .route(
            "/companies/{company_id}/reskontro/entries/{entry_id}/terms",
            axum::routing::post(subledger::record_terms),
        )
        .route(
            "/companies/{company_id}/reskontro/overview",
            get(subledger::overview),
        )
        .route(
            "/companies/{company_id}/parties/{party_id}/matches",
            get(subledger::party_matches),
        )
        .route(
            "/companies/{company_id}/reskontro/matches",
            axum::routing::post(subledger::create_match),
        )
        .route(
            "/companies/{company_id}/reskontro/matches/{match_id}",
            axum::routing::delete(subledger::delete_match),
        )
        .route(
            "/companies/{company_id}/accounts/{account_number}/reskontro",
            axum::routing::put(subledger::set_account_subledger),
        )
        .route(
            "/companies/{company_id}/accounts",
            get(chart_of_accounts::list_accounts).post(chart_of_accounts::create_account),
        )
        .route(
            "/companies/{company_id}/accounts/{account_number}",
            axum::routing::put(chart_of_accounts::update_account),
        )
        .route(
            "/companies/{company_id}/invoices",
            get(invoice::list_invoices).post(invoice::create_invoice),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}",
            get(invoice::get_invoice),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/credit-note",
            axum::routing::post(invoice::credit_note),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/pdf",
            get(invoice::invoice_pdf),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/ehf",
            get(invoice::invoice_ehf),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/send",
            axum::routing::post(dispatch::send_invoice),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/delivery-check",
            axum::routing::post(dispatch::delivery_check),
        )
        .route(
            "/companies/{company_id}/peppol/sender",
            get(peppol::sender_status).post(peppol::setup_sender),
        )
        .route(
            "/companies/{company_id}/peppol/receiver",
            get(peppol::receiver_status).post(peppol::set_receiver),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/reminders/{reminder_id}/send",
            axum::routing::post(dispatch::send_reminder),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/payments",
            axum::routing::post(invoice::register_payment),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/refunds",
            axum::routing::post(invoice::register_refund),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/loss",
            axum::routing::post(invoice::write_off),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/loss/recovery",
            axum::routing::post(invoice::recover),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/utsendelser",
            get(dispatch::list_dispatches),
        )
        .route(
            "/companies/{company_id}/payments/payable",
            get(payments::payable),
        )
        .route(
            "/companies/{company_id}/payments/runs",
            get(payments::list_runs).post(payments::create_run),
        )
        .route(
            "/companies/{company_id}/payments/runs/{run_id}/approve",
            axum::routing::post(payments::approve),
        )
        .route(
            "/companies/{company_id}/payments/runs/{run_id}/file",
            get(payments::file),
        )
        .route(
            "/companies/{company_id}/payments/runs/{run_id}/settle",
            axum::routing::post(payments::settle),
        )
        .route(
            "/companies/{company_id}/payments/runs/{run_id}/cancel",
            axum::routing::post(payments::cancel),
        )
        .route(
            "/companies/{company_id}/currency/rates",
            get(currency::list_rates).post(currency::add_rate),
        )
        .route(
            "/companies/{company_id}/currency/rates/fetch",
            axum::routing::post(currency::fetch_rates),
        )
        .route(
            "/companies/{company_id}/currency/regulate",
            axum::routing::post(currency::regulate),
        )
        .route(
            "/companies/{company_id}/expenses",
            get(expenses::list).post(expenses::create_draft),
        )
        .route(
            "/companies/{company_id}/expenses/receipts",
            axum::routing::post(expenses::create_receipt_draft),
        )
        .route(
            "/companies/{company_id}/expenses/claimants",
            get(expenses::claimants),
        )
        .route(
            "/companies/{company_id}/expenses/billable",
            get(expenses::billable),
        )
        .route(
            "/companies/{company_id}/expenses/addresses",
            get(expenses::addresses),
        )
        .route(
            "/companies/{company_id}/expenses/route",
            get(expenses::route),
        )
        .route(
            "/companies/{company_id}/expenses/{expense_id}/submit",
            axum::routing::post(expenses::submit),
        )
        .route(
            "/companies/{company_id}/expenses/{expense_id}/discard",
            axum::routing::post(expenses::discard),
        )
        .route(
            "/companies/{company_id}/expenses/utlegg",
            axum::routing::post(expenses::create_expense),
        )
        .route(
            "/companies/{company_id}/expenses/kjoring",
            get(expenses::mileage_rate).post(expenses::create_expense_run),
        )
        .route(
            "/companies/{company_id}/expenses/reise",
            get(expenses::travel_rates),
        )
        .route(
            "/companies/{company_id}/inbox/{document_id}/expense",
            axum::routing::post(expenses::from_inbox),
        )
        .route(
            "/companies/{company_id}/expenses/card-lines",
            get(cards::missing_receipts),
        )
        .route(
            "/companies/{company_id}/cards",
            get(cards::list).post(cards::create),
        )
        .route(
            "/companies/{company_id}/cards/{card_id}",
            axum::routing::put(cards::update),
        )
        .route(
            "/companies/{company_id}/expenses/reise/days",
            get(expenses::travel_days),
        )
        .route(
            "/companies/{company_id}/expenses/reise/preview",
            axum::routing::post(expenses::travel_preview),
        )
        .route(
            "/companies/{company_id}/expenses/{expense_id}",
            get(expenses::get).put(expenses::update_draft),
        )
        .route(
            "/companies/{company_id}/expenses/{expense_id}/receipt",
            get(expenses::receipt).put(expenses::replace_receipt),
        )
        .route(
            "/companies/{company_id}/expenses/{expense_id}/suggestion",
            get(expenses::suggestion),
        )
        .route(
            "/companies/{company_id}/expenses/{expense_id}/approve",
            axum::routing::post(expenses::approve),
        )
        .route(
            "/companies/{company_id}/expenses/{expense_id}/reject",
            axum::routing::post(expenses::reject),
        )
        .route(
            "/companies/{company_id}/expenses/{expense_id}/pay",
            axum::routing::post(expenses::pay),
        )
        .route(
            "/companies/{company_id}/employees",
            get(payroll::list_employees).post(payroll::create_employee),
        )
        .route(
            "/companies/{company_id}/business-units",
            get(payroll::business_units),
        )
        .route(
            "/companies/{company_id}/occupations",
            get(payroll::occupations),
        )
        .route(
            "/companies/{company_id}/employees/{employee_id}/employment",
            axum::routing::put(payroll::update_employment),
        )
        .route(
            "/companies/{company_id}/employees/{employee_id}/withholding",
            get(payroll::withholding_history).put(payroll::update_withholding),
        )
        .route(
            "/companies/{company_id}/employees/{employee_id}/end",
            axum::routing::put(payroll::end_employment),
        )
        .route(
            "/companies/{company_id}/employees/{employee_id}/holiday-rate",
            axum::routing::put(payroll::update_holiday_rate),
        )
        .route(
            "/companies/{company_id}/employees/{employee_id}/bank-account",
            axum::routing::put(payroll::update_bank_account),
        )
        .route(
            "/companies/{company_id}/employees/{employee_id}/link",
            axum::routing::post(payroll::link_employee).delete(payroll::unlink_employee),
        )
        .route(
            "/companies/{company_id}/employees/{employee_id}/link/history",
            get(payroll::employee_link_history),
        )
        .route(
            "/companies/{company_id}/payroll",
            get(payroll::list_payroll).post(payroll::run_payroll),
        )
        .route(
            "/companies/{company_id}/payroll/sick-pay",
            get(sick_pay::list),
        )
        .route(
            "/companies/{company_id}/payroll/sick-pay/refund-basis",
            axum::routing::put(sick_pay::set_refund_basis),
        )
        .route(
            "/companies/{company_id}/payroll/sick-pay/fetch",
            axum::routing::post(sick_pay::fetch),
        )
        .route(
            "/companies/{company_id}/payroll/sick-pay/settlements/{nav_id}",
            get(sick_pay::settlement_report),
        )
        .route(
            "/companies/{company_id}/payroll/sick-pay/{nav_reference_id}/draft",
            get(sick_pay::draft),
        )
        .route(
            "/companies/{company_id}/payroll/sick-pay/{nav_reference_id}/submit",
            axum::routing::post(sick_pay::submit),
        )
        .route(
            "/companies/{company_id}/payroll/sick-pay/submissions/{submission_id}/status",
            axum::routing::post(sick_pay::status),
        )
        .route("/companies/{company_id}/payroll/pension", get(pension::show))
        .route(
            "/companies/{company_id}/payroll/pension/agreements",
            axum::routing::post(pension::add_agreement),
        )
        .route(
            "/companies/{company_id}/payroll/pension/agreements/{agreement_id}",
            axum::routing::put(pension::end_agreement).delete(pension::remove_agreement),
        )
        .route(
            "/companies/{company_id}/payroll/pension/premiums",
            axum::routing::post(pension::register_premium),
        )
        .route(
            "/companies/{company_id}/payroll/pension/premiums/{premium_id}/cancel",
            axum::routing::post(pension::cancel_premium),
        )
        .route(
            "/companies/{company_id}/payroll/garnishments",
            get(garnishment::list).post(garnishment::register),
        )
        .route(
            "/companies/{company_id}/payroll/garnishments/fetch",
            axum::routing::post(garnishment::fetch),
        )
        .route(
            "/companies/{company_id}/payroll/garnishments/letters",
            axum::routing::post(garnishment::upload_letter),
        )
        .route(
            "/companies/{company_id}/payroll/garnishments/letters/{letter_id}",
            get(garnishment::letter),
        )
        .route(
            "/companies/{company_id}/payroll/garnishments/{order_id}",
            axum::routing::put(garnishment::change),
        )
        .route(
            "/companies/{company_id}/payroll/garnishments/{order_id}/stop",
            axum::routing::post(garnishment::stop),
        )
        .route(
            "/companies/{company_id}/payroll/garnishments/{order_id}/versions/{version}/attest",
            axum::routing::post(garnishment::attest),
        )
        .route(
            "/companies/{company_id}/payroll/garnishment-settings",
            axum::routing::put(garnishment::set_settings),
        )
        .route(
            "/companies/{company_id}/payroll/{run_id}/amelding",
            get(payroll::amelding),
        )
        .route(
            "/companies/{company_id}/payroll/{run_id}/amelding/submissions",
            get(payroll::list_amelding_submissions).post(payroll::submit_amelding),
        )
        .route(
            "/companies/{company_id}/payroll/{run_id}/amelding/submissions/{submission_id}/feedback",
            axum::routing::post(payroll::amelding_feedback),
        )
        .route(
            "/companies/{company_id}/payroll/months/{period}/amelding",
            get(payroll::amelding_month),
        )
        .route(
            "/companies/{company_id}/payroll/months/{period}/amelding/submissions",
            get(payroll::list_month_amelding_submissions).post(payroll::submit_month_amelding),
        )
        .route(
            "/companies/{company_id}/payroll/months/{period}/amelding/submissions/{submission_id}/feedback",
            axum::routing::post(payroll::month_amelding_feedback),
        )
        // Altinn Events' webhook (docs/lonn.md): public by necessity, and
        // therefore trusts nothing it is told.
        .route("/webhooks/altinn", axum::routing::post(payroll::altinn_event))
        .route(
            "/companies/{company_id}/payroll/statements",
            get(annual_statement::list),
        )
        .route(
            "/companies/{company_id}/payroll/statements/{year}/{employee_id}",
            get(annual_statement::pdf),
        )
        .route(
            "/companies/{company_id}/payroll/statements/{year}/{employee_id}/send",
            axum::routing::post(annual_statement::send),
        )
        .route(
            "/companies/{company_id}/payroll/{run_id}/reverse",
            axum::routing::post(payroll::reverse_run),
        )
        .route(
            "/companies/{company_id}/payroll/{run_id}/slip/{employee_id}",
            get(payroll::payslip_pdf),
        )
        .route(
            "/companies/{company_id}/payroll/hours/{employee_id}",
            get(payroll::payroll_hours),
        )
        .route(
            "/companies/{company_id}/employees/{employee_id}/income-report",
            get(sick_pay::income_preview),
        )
        .route(
            "/companies/{company_id}/shareholders",
            get(share_register::list_shareholders).post(share_register::create_shareholder),
        )
        .route(
            "/companies/{company_id}/shareholders/transaction-types",
            get(share_register::transaction_types),
        )
        .route(
            "/companies/{company_id}/shareholders/{shareholder_id}/contact",
            axum::routing::put(share_register::update_contact),
        )
        .route(
            "/companies/{company_id}/share-events",
            get(share_register::list_events).post(share_register::create_event),
        )
        .route(
            "/companies/{company_id}/dividends",
            get(share_register::list_dividends).post(share_register::create_dividend),
        )
        .route(
            "/companies/{company_id}/tax-cards",
            get(tax_card::list).post(tax_card::order),
        )
        .route(
            "/companies/{company_id}/altinn/system-user",
            get(altinn::status).post(altinn::request),
        )
        .route(
            "/companies/{company_id}/altinn/system-user/check",
            axum::routing::post(altinn::check),
        )
        .route(
            "/companies/{company_id}/altinn/system-user/change",
            axum::routing::post(altinn::change),
        )
        .route(
            "/firms/{firm_id}/altinn/client-system-user",
            get(altinn::firm_status).post(altinn::firm_request),
        )
        .route(
            "/firms/{firm_id}/altinn/client-system-user/check",
            axum::routing::post(altinn::firm_check),
        )
        .route(
            "/companies/{company_id}/tax-cards/{order_id}/answer",
            axum::routing::post(tax_card::answer),
        )
        .route("/companies/{company_id}/frister", get(deadlines::view))
        .route(
            "/companies/{company_id}/frister/fetch",
            axum::routing::post(deadlines::fetch),
        )
        .route("/companies/{company_id}/terms", get(terms::status))
        .route(
            "/companies/{company_id}/authority-calls",
            get(terms::authority_calls),
        )
        .route(
            "/companies/{company_id}/terms/accept",
            axum::routing::post(terms::accept),
        )
        .route(
            "/companies/{company_id}/saft/submit",
            axum::routing::post(control_submission::submit),
        )
        .route(
            "/companies/{company_id}/saft/submissions",
            get(control_submission::list),
        )
        .route(
            "/companies/{company_id}/reports/selvstendig",
            get(contractor_payments::report),
        )
        .route(
            "/companies/{company_id}/reports/selvstendig/submissions",
            get(contractor_payments::list_submissions).post(contractor_payments::submit),
        )
        .route(
            "/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/outcome",
            axum::routing::post(contractor_payments::outcome),
        )
        .route(
            "/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/documents/{index}",
            get(contractor_payments::document),
        )
        .route(
            "/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/deviations",
            get(contractor_payments::deviations),
        )
        .route(
            "/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/copies",
            get(contractor_payments::copies),
        )
        .route(
            "/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/copies/{record}",
            get(contractor_payments::copy_pdf),
        )
        .route(
            "/companies/{company_id}/reports/selvstendig/submissions/{submission_id}/copies/{record}/send",
            axum::routing::post(contractor_payments::send_copy),
        )
        .route(
            "/companies/{company_id}/parties/{party_id}/self-employed",
            get(contractor_payments::assessment).post(contractor_payments::assess),
        )
        .route(
            "/companies/{company_id}/reports/aksjonaeroppgave",
            get(share_register::tax_return),
        )
        .route(
            "/companies/{company_id}/reports/aksjonaeroppgave/submissions",
            get(share_register::list_tax_return_submissions)
                .post(share_register::submit_tax_return),
        )
        .route(
            "/companies/{company_id}/reports/aksjonaeroppgave/submissions/{submission_id}/outcome",
            axum::routing::post(share_register::tax_return_outcome),
        )
        .route(
            "/companies/{company_id}/reports/aksjonaeroppgave/submissions/{submission_id}/documents/{index}",
            get(share_register::tax_return_document),
        )
        .route(
            "/companies/{company_id}/assets",
            get(asset::list).post(asset::create),
        )
        .route(
            "/companies/{company_id}/assets/depreciate",
            axum::routing::post(asset::depreciate),
        )
        .route("/companies/{company_id}/assets/saldo", get(asset::balance))
        .route(
            "/companies/{company_id}/capital-goods",
            get(asset::list_capital_goods),
        )
        .route(
            "/companies/{company_id}/capital-goods/adjust",
            axum::routing::post(asset::adjust_capital_goods),
        )
        .route(
            "/companies/{company_id}/capital-goods/{capital_good_id}/use",
            axum::routing::post(asset::record_capital_good_use),
        )
        .route(
            "/companies/{company_id}/capital-goods/{capital_good_id}/lump-sum",
            axum::routing::post(asset::capital_good_lump_sum),
        )
        .route(
            "/companies/{company_id}/assets/{asset_id}/capital-good",
            axum::routing::post(asset::register_capital_good),
        )
        .route(
            "/companies/{company_id}/owner-equity",
            axum::routing::post(owner_equity::create),
        )
        .route(
            "/companies/{company_id}/arsavslutning",
            get(year_end::list).post(year_end::close),
        )
        .route(
            "/companies/{company_id}/arsavslutning/{year}/forslag",
            get(year_end::suggestion),
        )
        .route(
            "/companies/{company_id}/kassaoppgjor",
            axum::routing::post(cash_register::daily_settlement),
        )
        .route(
            "/companies/{company_id}/kassaoppgjor/rapport",
            axum::routing::post(cash_register::daily_settlement_with_report),
        )
        .route(
            "/companies/{company_id}/balansedokumentasjon",
            get(balance_documentation::status).post(balance_documentation::reconcile),
        )
        .route(
            "/companies/{company_id}/balansedokumentasjon/vedlegg",
            axum::routing::post(balance_documentation::reconcile_with_attachment),
        )
        .route(
            "/companies/{company_id}/balansedokumentasjon/historikk",
            get(balance_documentation::history),
        )
        .route(
            "/companies/{company_id}/balansedokumentasjon/{id}/vedlegg",
            get(balance_documentation::attachment),
        )
        .route(
            "/companies/{company_id}/periodiseringer",
            get(accrual::list).post(accrual::create),
        )
        .route(
            "/companies/{company_id}/periodiseringer/{id}/stopp",
            axum::routing::post(accrual::stopp),
        )
        .route(
            "/companies/{company_id}/periodiseringer/{id}/kjor",
            axum::routing::post(accrual::run),
        )
        .route(
            "/companies/{company_id}/periodiseringer/{id}/kjoringer",
            get(accrual::runs),
        )
        .route(
            "/companies/{company_id}/assets/{asset_id}/dispose",
            axum::routing::post(asset::dispose),
        )
        .route(
            "/companies/{company_id}/assets/{asset_id}/runs",
            get(asset::runs),
        )
        .route(
            "/companies/{company_id}/products",
            get(product::list).post(product::create),
        )
        .route(
            "/companies/{company_id}/products/{number}",
            axum::routing::put(product::update),
        )
        .route("/companies/{company_id}/inventory", get(product::inventory))
        .route(
            "/companies/{company_id}/inventory/movements",
            get(product::movements).post(product::register_movement),
        )
        .route(
            "/companies/{company_id}/inventory/count",
            axum::routing::post(product::count),
        )
        .route(
            "/companies/{company_id}/timesheet",
            get(timesheet::list).post(timesheet::create),
        )
        .route(
            "/companies/{company_id}/timesheet/summary",
            get(timesheet::summary),
        )
        .route(
            "/companies/{company_id}/timesheet/unbilled",
            get(timesheet::unbilled),
        )
        .route(
            "/companies/{company_id}/timesheet/invoice",
            axum::routing::post(timesheet::bill),
        )
        .route(
            "/companies/{company_id}/timesheet/lock",
            get(timesheet::get_lock).put(timesheet::set_lock),
        )
        .route(
            "/companies/{company_id}/timesheet/{entry_id}",
            axum::routing::put(timesheet::update).delete(timesheet::delete),
        )
        .route(
            "/companies/{company_id}/settings",
            get(settings::get_settings).put(settings::update_settings),
        )
        .route(
            "/companies/{company_id}/settings/registrering",
            axum::routing::post(settings::set_registrering),
        )
        .route(
            "/companies/{company_id}/settings/logo",
            get(settings::get_logo)
                .put(settings::put_logo)
                .delete(settings::delete_logo),
        )
        .route(
            "/companies/{company_id}/subscription",
            get(subscription::subscription_status).post(subscription::start_subscription),
        )
        .route(
            "/companies/{company_id}/subscription/card-setup",
            axum::routing::post(subscription::card_setup),
        )
        .route(
            "/companies/{company_id}/subscription/change",
            axum::routing::post(subscription::change_plan),
        )
        .route(
            "/companies/{company_id}/subscription/cancel",
            axum::routing::post(subscription::cancel_subscription),
        )
        .route(
            "/companies/{company_id}/subscription/payer/end",
            axum::routing::post(subscription::take_payment_back),
        )
        .route(
            "/firms/{firm_id}/billing",
            get(subscription::firm_billing).put(subscription::set_firm_billing),
        )
        .route(
            "/firms/{firm_id}/billing/clients/{company_id}",
            axum::routing::post(subscription::take_over),
        )
        .route(
            "/firms/{firm_id}/billing/clients/{company_id}/end",
            axum::routing::post(subscription::let_go),
        )
        // Open route: authenticated by the webhook signature, not by a token.
        // Namespaced by provider because the card rail is deliberately
        // replaceable (docs/abonnement.md §5) — a later Nets Easy or Dintero
        // endpoint sits beside this one instead of renaming it.
        .route(
            "/webhooks/stripe",
            axum::routing::post(subscription::stripe_webhook),
        )
        .route(
            "/webhooks/recommand",
            axum::routing::post(peppol::recommand_webhook),
        )
        .route(
            "/companies/{company_id}/parties/{party_id}/contact",
            axum::routing::put(settings::update_party_contact),
        )
        .route(
            "/companies/{company_id}/quotes",
            get(sales_document::list_quotes).post(sales_document::create_quote),
        )
        .route(
            "/companies/{company_id}/quotes/{quote_id}",
            get(sales_document::document_lines).put(sales_document::update_quote),
        )
        .route(
            "/companies/{company_id}/quotes/{quote_id}/status",
            axum::routing::post(sales_document::quote_status),
        )
        .route(
            "/companies/{company_id}/quotes/{quote_id}/order",
            axum::routing::post(sales_document::quote_to_order),
        )
        .route(
            "/companies/{company_id}/quotes/{quote_id}/pdf",
            get(sales_document::pdf),
        )
        .route(
            "/companies/{company_id}/orders",
            get(sales_document::list_orders).post(sales_document::create_order),
        )
        .route(
            "/companies/{company_id}/orders/{order_id}/invoice",
            axum::routing::post(sales_document::order_to_invoice),
        )
        .route(
            "/companies/{company_id}/orders/{order_id}/close",
            axum::routing::post(sales_document::close_order),
        )
        .route(
            "/companies/{company_id}/orders/{order_id}/pdf",
            get(sales_document::pdf),
        )
        .route(
            "/companies/{company_id}/invoice-templates",
            get(invoice_template::list).post(invoice_template::create),
        )
        .route(
            "/companies/{company_id}/invoice-templates/{template_id}",
            axum::routing::put(invoice_template::update),
        )
        .route(
            "/companies/{company_id}/invoice-templates/{template_id}/generate",
            axum::routing::post(invoice_template::generate),
        )
        .route(
            "/companies/{company_id}/invoice-templates/{template_id}/runs",
            get(invoice_template::runs),
        )
        .route(
            "/companies/{company_id}/bulk-invoices",
            get(bulk_invoice::list).post(bulk_invoice::create),
        )
        .route(
            "/companies/{company_id}/bulk-invoices/{run_id}",
            get(bulk_invoice::get),
        )
        .route(
            "/companies/{company_id}/bulk-invoices/{run_id}/issue",
            axum::routing::post(bulk_invoice::issue),
        )
        .route(
            "/companies/{company_id}/invoices/overdue",
            get(reminders::overdue),
        )
        .route(
            "/companies/{company_id}/invoices/paid-late",
            get(reminders::paid_late),
        )
        .route(
            "/companies/{company_id}/invoices/series",
            get(invoice::get_series).put(invoice::set_series),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/reminders",
            get(reminders::list_reminders).post(reminders::create_reminder),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/reminders/pause",
            axum::routing::post(auto_reminders::pause),
        )
        .route(
            "/companies/{company_id}/reminders/automatic",
            get(auto_reminders::get).put(auto_reminders::set),
        )
        .route(
            "/companies/{company_id}/invoices/{invoice_id}/reminders/{reminder_id}",
            get(reminders::reminder_document),
        )
        .route(
            "/companies/{company_id}/inbox",
            get(inbox::list).post(inbox::upload),
        )
        .route(
            "/companies/{company_id}/inbox/settings",
            get(email::settings),
        )
        .route(
            "/companies/{company_id}/inbox/settings/address",
            axum::routing::post(email::rotate_address),
        )
        .route(
            "/companies/{company_id}/inbox/settings/senders",
            axum::routing::post(email::add_sender),
        )
        .route(
            "/companies/{company_id}/inbox/settings/senders/{sender_id}",
            axum::routing::delete(email::remove_sender),
        )
        .route("/companies/{company_id}/inbox/mail", get(email::list_mail))
        .route(
            "/companies/{company_id}/inbox/mail/{mail_id}/release",
            axum::routing::post(email::release),
        )
        .route(
            "/companies/{company_id}/inbox/mail/{mail_id}/reject",
            axum::routing::post(email::reject),
        )
        .route(
            "/companies/{company_id}/inbox/{document_id}/content",
            get(inbox::download),
        )
        .route(
            "/companies/{company_id}/inbox/{document_id}/bokfor",
            axum::routing::post(inbox::bokfor),
        )
        .route(
            "/companies/{company_id}/inbox/{document_id}/avvis",
            axum::routing::post(inbox::avvis),
        )
        .route(
            "/companies/{company_id}/inbox/{document_id}/ehf",
            get(inbox::ehf_suggestion),
        )
        .route(
            "/companies/{company_id}/inbox/{document_id}/forslag",
            get(inbox::suggestion),
        )
        .route(
            "/companies/{company_id}/inbox/{document_id}/attester",
            axum::routing::post(approval::attester),
        )
        .route(
            "/companies/{company_id}/inbox/{document_id}/attestering",
            get(approval::trail),
        )
        .route(
            "/companies/{company_id}/attestering/policy",
            get(approval::get_policy).post(approval::set_policy),
        )
        .route("/companies/{company_id}/members", get(approval::members))
        .route("/companies/{company_id}/access", get(members::list_access))
        .route(
            "/companies/{company_id}/access/history",
            get(members::access_history),
        )
        .route(
            "/companies/{company_id}/access/{person_id}",
            axum::routing::put(members::set_role).delete(members::revoke_access),
        )
        .route(
            "/companies/{company_id}/access/{person_id}/restore",
            axum::routing::post(members::restore_access),
        )
        .route(
            "/companies/{company_id}/invitations",
            get(members::list_invitations).post(members::invite),
        )
        .route(
            "/companies/{company_id}/invitations/{invitation_id}",
            axum::routing::delete(members::revoke_invitation),
        )
        .route(
            "/companies/{company_id}/invitations/{invitation_id}/resend",
            axum::routing::post(dispatch::resend_invitation),
        )
        .route(
            "/companies/{company_id}/roles",
            get(roles::list_roles).post(roles::create_role),
        )
        .route("/companies/{company_id}/roles/history", get(roles::history))
        .route(
            "/companies/{company_id}/roles/{role_id}",
            axum::routing::put(roles::set_rights),
        )
        .route(
            "/companies/{company_id}/roles/{role_id}/deactivate",
            axum::routing::post(roles::deactivate),
        )
        .route(
            "/companies/{company_id}/roles/{role_id}/restore",
            axum::routing::post(roles::restore),
        )
        .route(
            "/companies/{company_id}/period-lock",
            get(period::get_period_lock).put(period::set_period_lock),
        )
        .route(
            "/companies/{company_id}/vouchers",
            get(period::list_vouchers).post(chart_of_accounts::post_manual_voucher),
        )
        .route(
            "/companies/{company_id}/vouchers/{voucher_id}",
            get(period::get_voucher),
        )
        .route(
            "/companies/{company_id}/threads/{kind}",
            get(anchor_thread::summaries),
        )
        .route(
            "/companies/{company_id}/threads/{kind}/{anchor_id}",
            get(anchor_thread::get).post(anchor_thread::post),
        )
        .route(
            "/companies/{company_id}/threads/{kind}/{anchor_id}/read",
            axum::routing::post(anchor_thread::read),
        )
        .route(
            "/companies/{company_id}/vouchers/{voucher_id}/reverse",
            axum::routing::post(period::reverse_voucher),
        )
        .route(
            "/companies/{company_id}/vouchers/{voucher_id}/attachments",
            get(period::list_voucher_attachments).post(period::upload_attachment),
        )
        .route(
            "/companies/{company_id}/attachments/{attachment_id}",
            get(period::download_attachment),
        )
        // Vendor access made visible to the one it touched (docs/auth.md §8):
        // the company's own admins read what the platform did here.
        .route(
            "/companies/{company_id}/platform-access",
            get(platform::company_platform_access),
        )
        .route(
            "/companies/{company_id}/support-access",
            get(support_access::company_list),
        )
        .route(
            "/companies/{company_id}/support-access/{access_id}/end",
            axum::routing::post(support_access::company_end),
        )
        // The /platform sub-router (docs/auth.md §8) — its own guard + log
        // middleware; nothing here reaches any company's ledger.
        .merge(platform::platform_router(state.clone()))
        .layer(axum::middleware::from_fn(access::support_scope))
        // Attachments and statement uploads need more than axum's 2 MB default.
        .layer(axum::extract::DefaultBodyLimit::max(20 * 1024 * 1024))
        // Hardening on EVERY response (#64): nosniff and Referrer-Policy
        // always, CSP on HTML. One seam, so no endpoint can forget.
        .layer(axum::middleware::from_fn(herding::security_headers))
        .layer(compression_layer())
        .layer(axum::middleware::from_fn(request_timing))
        .layer(catch_panic_layer())
        .with_state(state);
    mcp::mount(api, mcp)
}

/// Gzip for text only: the portal bundle (~400 KB -> ~120 KB) and JSON.
/// PDFs, images and uploaded documents are already compressed or opaque,
/// and squeezing a 20 MB attachment would cost CPU for nothing. Gzip, not
/// brotli: it reuses flate2 and keeps per-stream memory small, which the
/// 64 MB frugality budget cares about.
fn compression_layer()
-> tower_http::compression::CompressionLayer<impl tower_http::compression::Predicate> {
    use tower_http::compression::predicate::{Predicate, SizeAbove};
    let text = |_: axum::http::StatusCode,
                _: axum::http::Version,
                headers: &axum::http::HeaderMap,
                _: &axum::http::Extensions| {
        headers
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(is_compressible)
    };
    tower_http::compression::CompressionLayer::new().compress_when(SizeAbove::new(1024).and(text))
}

fn is_compressible(content_type: &str) -> bool {
    let mime = content_type.split(';').next().unwrap_or("").trim();
    // An event stream must reach the browser event by event; gzip would
    // hold it back until a block filled (the chat, docs/meldinger.md).
    (mime.starts_with("text/") && mime != "text/event-stream")
        || matches!(
            mime,
            "application/json"
                | "application/javascript"
                | "application/manifest+json"
                | "application/xml"
                | "image/svg+xml"
        )
}

/// Requests slower than this are logged with their duration.
const SLOW_REQUEST_MS: u128 = 250;

/// Measures every request: `Server-Timing: app;dur=…` on the response, so the
/// browser's devtools show server time apart from the network, and a log line
/// for anything slow. The path is logged without its query string, which can
/// carry search terms and hashes.
async fn request_timing(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let started = std::time::Instant::now();
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let mut response = next.run(request).await;
    let elapsed = started.elapsed();
    if let Ok(value) =
        axum::http::HeaderValue::from_str(&format!("app;dur={:.1}", elapsed.as_secs_f64() * 1000.0))
    {
        response.headers_mut().insert("server-timing", value);
    }
    if elapsed.as_millis() >= SLOW_REQUEST_MS {
        eprintln!(
            "slow request: {method} {path} -> {} in {} ms",
            response.status().as_u16(),
            elapsed.as_millis()
        );
    }
    response
}

/// One bad request must NEVER take the process down for everybody else.
///
/// Two things ensure that, and they are different: the process survives
/// because we build with `panic=unwind` and tokio isolates the panicking
/// task (which is why `panic="abort"` is left out of the release profile
/// — see Cargo.toml), while the CLIENT gets a response because this layer
/// exists. Without the layer the connection would simply be cut, with no
/// status.
///
/// The layer is built here, in one place, so the test can exercise
/// exactly the layer `router()` mounts.
pub fn catch_panic_layer()
-> tower_http::catch_panic::CatchPanicLayer<fn(Box<dyn std::any::Any + Send + 'static>) -> Response>
{
    tower_http::catch_panic::CatchPanicLayer::custom(
        panikk_til_500 as fn(Box<dyn std::any::Any + Send + 'static>) -> Response,
    )
}

/// Turns a panic into a 500. The detail is logged server-side; the client gets
/// en nøytral melding — en panikk sier ofte noe om interne data.
fn panikk_til_500(panikk: Box<dyn std::any::Any + Send + 'static>) -> Response {
    let detail = panikk
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panikk.downcast_ref::<&str>().copied())
        .unwrap_or("(ukjent panikk)");
    eprintln!("panikk i forespørselshåndtering: {detail}");
    (
        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        r#"{"error":"intern feil"}"#,
    )
        .into_response()
}

async fn health() -> &'static str {
    "ok"
}

async fn job_health(State(state): State<AppState>) -> Result<Json<serde_json::Value>, ApiError> {
    let ok = regnmed_db::job_health_ok(&state.pool).await?;
    Ok(Json(json!({ "ok": ok })))
}

/// A company's subscription status as `/me` shows it.
async fn subscription_json(
    state: &AppState,
    company_id: uuid::Uuid,
) -> Result<serde_json::Value, ApiError> {
    use regnmed_core::subscription::Status;
    let status = regnmed_db::subscription::status_for(&state.pool, company_id).await?;
    let date = match status {
        Status::Active => None,
        Status::Trial { to } => Some(to),
        Status::Grace { blocked_from } => Some(blocked_from),
        Status::Blocked { since } => Some(since),
    };
    Ok(json!({ "status": status.slug(), "dato": date.map(|d| d.to_string()) }))
}

/// Who am I, and which companies may I act for — the resolution every
/// other endpoint will build on.
async fn me(
    State(state): State<AppState>,
    person: AuthPerson,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Invitations are redeemed here, once we know who is asking and
    // which e-mail address the token carries. An invitation is addressed
    // to an ADDRESS, not to a person — the person does not exist to look
    // up before they have logged in (#53, docs/auth.md).
    //
    // The same pattern as oppdrag: the access becomes visible without a
    // fresh login, because the portal calls /me when the session starts.
    // Putting the lookup in the extractor would cost a query on EVERY
    // request for something that happens once.
    let nye = regnmed_db::members::redeem_invitations(&state.pool, person.person_id).await?
        + regnmed_db::firm_members::redeem_invitations(&state.pool, person.person_id).await?;

    // One entry per company: a person can reach the same company by
    // several routes (direct membership and a firm's oppdrag), and the
    // portal lists companies keyed by id. The rights below are the union
    // of every route regardless.
    // A firm's client invitations are NOT redeemed here: accepting one
    // onboards a company and gives a firm an oppdrag, which the
    // recipient must choose to do (#419 F1).
    let client_invitations = if person.integration.is_none() {
        regnmed_db::client_invitation::incoming(&state.pool, person.person_id).await?
    } else {
        Vec::new()
    };

    let access = regnmed_db::one_per_company(
        regnmed_db::company_access_for_person(&state.pool, person.person_id).await?,
    );

    // Platform role (docs/auth.md §8), so the portal can show the
    // Plattform view. Deliberately separate from `companies`: a platform
    // role grants no company access and never appears in that list.
    let plattform = if person.integration.is_none() {
        regnmed_db::active_platform_role(&state.pool, person.person_id).await?
    } else {
        None
    };

    // Abonnementsstatus per selskap (#65): portalen viser banneret her,
    // and the block itself sits in the access guard. One lookup per
    // distinct company — the list is short (a person's companies, not all).
    let mut subscription = std::collections::HashMap::new();
    for a in &access {
        if let std::collections::hash_map::Entry::Vacant(e) = subscription.entry(a.company_id) {
            e.insert(subscription_json(&state, a.company_id).await?);
        }
    }
    let ids: Vec<uuid::Uuid> = subscription.keys().copied().collect();
    let closed = regnmed_db::company_closure::closed_among(&state.pool, &ids).await?;

    // Rettighetene per selskap, so the portal can show only controls
    // that will succeed. DISPLAY ONLY — the server's guard decides, the
    // portal just stops offering buttons that would 403 (docs/auth.md).
    let mut rights = std::collections::HashMap::new();
    for a in &access {
        if let std::collections::hash_map::Entry::Vacant(e) = rights.entry(a.company_id) {
            let slugs = access::lookup(&state, person.person_id, a.company_id)
                .await?
                .map(|t| t.right_slugs())
                .unwrap_or_default();
            e.insert(slugs);
        }
    }

    // Support access (docs/auth.md §8). `support_access` is what the caller,
    // as BogenTech staff, has open: beside `companies`, not in it, since it
    // is no membership.
    let mut own_support = Vec::new();
    if plattform.is_some() {
        for a in regnmed_db::support_access::active_for(&state.pool, person.person_id).await? {
            let closed = regnmed_db::company_closure::closed(&state.pool, a.company_id).await?;
            own_support.push(json!({
                "id": a.id,
                "company_id": a.company_id,
                "orgnr": a.orgnumber,
                "name": a.company_name,
                "orgform": a.org_form,
                "abonnement": subscription_json(&state, a.company_id).await?,
                "closed": closed,
                "expires_at": a.expires_at.to_rfc3339(),
                "changes": a.changes,
                "payroll": a.payroll,
                "rettigheter": access::support_rights(a.changes, a.payroll)
                    .iter().map(|r| r.slug()).collect::<Vec<_>>(),
            }));
        }
    }

    Ok(Json(json!({
        "support_access": own_support,
        "person_id": person.own_id(),
        "nye_tilganger": nye,
        "klientinvitasjoner": client_invitations.iter().map(|i| json!({
            "id": i.id,
            "byra": i.firm_name,
            "byra_kind": i.firm_kind,
            "role": i.role,
            "orgnr": i.orgnumber,
            "navn": i.company_name,
            "melding": i.message,
            "selskap_finnes": i.company_exists,
        })).collect::<Vec<_>>(),
        "sub": person.sub,
        "name": person.name,
        "email": person.email,
        "plattform": plattform.map(|p| json!({
            "rolle": p.role,
            "valid_to": p.valid_to.to_string(),
        })),
        "companies": access
            .iter()
            .map(|a| json!({
                "company_id": a.company_id,
                "orgnr": a.orgnumber,
                "name": a.name,
                "orgform": a.org_form,
                "access": a.access,
                "via": a.via,
                "abonnement": subscription.get(&a.company_id),
                // Closed (#72): reading and export only.
                "closed": closed.contains_key(&a.company_id),
                // When its data goes (docs/personvern.md §6).
                "deletes_on": closed.get(&a.company_id),
                "rettigheter": rights.get(&a.company_id),
            }))
            .collect::<Vec<_>>(),
    })))
}

#[cfg(test)]
mod timing_tests {
    use axum::{Router, body::Body, http::Request, routing::get};
    use tower::ServiceExt;

    #[tokio::test]
    async fn every_response_carries_server_timing() {
        let app = Router::new()
            .route("/", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(super::request_timing));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/?q=secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let timing = response.headers()["server-timing"].to_str().unwrap();
        assert!(timing.starts_with("app;dur="), "{timing}");
    }

    #[tokio::test]
    async fn text_is_gzipped_and_documents_are_not() {
        let big = "x".repeat(4096);
        let (js, pdf) = (big.clone(), big);
        let app = Router::new()
            .route(
                "/app.js",
                get(move || async move { ([("content-type", "text/javascript")], js) }),
            )
            .route(
                "/a.pdf",
                get(move || async move { ([("content-type", "application/pdf")], pdf) }),
            )
            .route("/small", get(|| async { axum::Json("tiny") }))
            .layer(super::compression_layer());
        let encoding = |path: &'static str| {
            let app = app.clone();
            async move {
                let response = app
                    .oneshot(
                        Request::builder()
                            .uri(path)
                            .header("accept-encoding", "gzip")
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                response
                    .headers()
                    .get("content-encoding")
                    .map(|v| v.to_str().unwrap().to_owned())
            }
        };
        assert_eq!(encoding("/app.js").await.as_deref(), Some("gzip"));
        assert_eq!(encoding("/a.pdf").await, None);
        assert_eq!(encoding("/small").await, None);
    }
}

#[cfg(test)]
#[test]
fn an_event_stream_is_never_compressed() {
    assert!(!is_compressible("text/event-stream"));
    assert!(is_compressible("text/html; charset=utf-8"));
}
