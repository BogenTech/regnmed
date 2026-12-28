//! Leaving regnmed (#72, docs/personvern.md): everything comes out in one
//! file whatever state the company is in, and a closed company takes
//! nothing new. Requires DATABASE_URL (skips otherwise).

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::{BTreeSet, HashMap};
use std::process::Command;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use axum::body::{Body, BodyDataStream};
use axum::http::{Request, StatusCode};
use chrono::{Months, NaiveDate, Utc};
use futures_util::StreamExt;
use regnmed_api::{AppState, router};
use regnmed_core::Ore;
use regnmed_core::hash::sha256;
use regnmed_core::voucher::{EntryDraft, VoucherDraft};
use regnmed_db::{company_closure, company_deletion, company_export};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestIdp, make_invoiceable, test_state, unique_orgnumber};

async fn raw(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Vec<u8>) {
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "application/json")
                .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 << 20)
        .await
        .expect("the whole body arrives");
    (status, bytes.to_vec())
}

async fn call(
    state: &AppState,
    method: &str,
    uri: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (status, bytes) = raw(state, method, uri, bearer, body).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn line(account: &str, ore: i64) -> EntryDraft {
    EntryDraft {
        account_number: account.into(),
        amount: Ore(ore),
        vat_code: None,
        description: None,
        party_no: None,
        department: None,
        project: None,
        currency: None,
    }
}

struct Scene {
    state: AppState,
    idp: TestIdp,
    company: Uuid,
    admin: String,
}

impl Scene {
    async fn new(name: &str) -> Option<Scene> {
        let idp = TestIdp::new();
        let state = test_state(&idp).await?;
        let company = regnmed_db::create_company(&state.pool, &unique_orgnumber(), name)
            .await
            .unwrap();
        make_invoiceable(&state.pool, company).await;
        regnmed_db::ensure_journal(&state.pool, company, "GL", "Hovedbok")
            .await
            .unwrap();
        for (number, name) in [
            ("1200", "Maskiner"),
            ("1920", "Bank"),
            ("6000", "Avskrivning"),
            ("6800", "Kontorrekvisita"),
        ] {
            regnmed_db::ensure_account(&state.pool, company, number, name)
                .await
                .unwrap();
        }
        let mut scene = Scene {
            state,
            idp,
            company,
            admin: String::new(),
        };
        scene.admin = scene.member("admin").await;
        Some(scene)
    }

    async fn member(&self, role: &str) -> String {
        let sub = format!("{role}|{}", Uuid::new_v4());
        let person = regnmed_db::ensure_person(&self.state.pool, &sub, Some("Ada Admin"), None)
            .await
            .unwrap();
        regnmed_db::ensure_company_member(&self.state.pool, self.company, person, role)
            .await
            .unwrap();
        self.idp.token(&sub, "Ada Admin")
    }

    fn uri(&self, rest: &str) -> String {
        format!("/companies/{}{rest}", self.company)
    }

    async fn post(&self, text: &str, ore: i64) -> anyhow::Result<regnmed_db::PostedVoucher> {
        regnmed_db::post_voucher(
            &self.state.pool,
            self.company,
            &VoucherDraft {
                journal_code: "GL".into(),
                voucher_date: Utc::now().date_naive(),
                description: text.into(),
                reverses: None,
                entries: vec![line("6800", ore), line("1920", -ore)],
            },
            "test",
        )
        .await
    }

    async fn close(&self, closed: bool) -> (StatusCode, Value) {
        call(
            &self.state,
            "POST",
            &self.uri("/closure"),
            &self.admin,
            Some(json!({ "closed": closed, "note": "Bytter system" })),
        )
        .await
    }

    /// 72 MB of documents on one voucher.
    async fn attach_large(&self) {
        let voucher = self.post("Stort", 100_00).await.unwrap();
        for n in 0..12_u8 {
            regnmed_db::add_attachment(
                &self.state.pool,
                self.company,
                voucher.id,
                "stor.pdf",
                "application/pdf",
                &vec![n; 6 << 20],
                "test",
            )
            .await
            .unwrap();
        }
    }

    async fn export_stream(&self) -> BodyDataStream {
        let request = Request::builder()
            .uri(self.uri("/export"))
            .header("authorization", format!("Bearer {}", self.admin))
            .body(Body::empty())
            .unwrap();
        let response = router(self.state.clone()).oneshot(request).await.unwrap();
        response.into_body().into_data_stream()
    }

    async fn person(&self) -> Uuid {
        sqlx::query_scalar("select person_id from company_member where company_id = $1 limit 1")
            .bind(self.company)
            .fetch_one(&self.state.pool)
            .await
            .unwrap()
    }

    /// The archive, unpacked by `unzip`: path -> content.
    async fn export(&self) -> HashMap<String, Vec<u8>> {
        let (status, zip) = raw(&self.state, "GET", &self.uri("/export"), &self.admin, None).await;
        assert_eq!(status, StatusCode::OK);
        let dir = std::env::temp_dir().join(format!("regnmed-export-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("a.zip");
        std::fs::write(&file, zip).unwrap();
        // Python reads the names as UTF-8 whatever the locale; unzip does not.
        let listed = Command::new("python3")
            .args([
                "-c",
                "import sys, zipfile\nzipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])",
                file.to_str().unwrap(),
                dir.join("ut").to_str().unwrap(),
            ])
            .output()
            .expect("python3 is needed to unpack the archive");
        assert!(
            listed.status.success(),
            "{}",
            String::from_utf8_lossy(&listed.stderr)
        );
        let mut files = HashMap::new();
        let root = dir.join("ut");
        let mut todo = vec![root.clone()];
        while let Some(at) = todo.pop() {
            for entry in std::fs::read_dir(at).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    todo.push(path);
                } else {
                    let name = path.strip_prefix(&root).unwrap().to_str().unwrap();
                    files.insert(name.to_string(), std::fs::read(&path).unwrap());
                }
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
        files
    }
}

fn text(files: &HashMap<String, Vec<u8>>, name: &str) -> String {
    let bytes = files
        .get(name)
        .unwrap_or_else(|| panic!("{name} is not in the archive: {:?}", files.keys()));
    String::from_utf8(bytes.clone()).unwrap()
}

/// Reads until the end or until `enough` bytes have come.
async fn drain(body: &mut BodyDataStream, enough: usize) -> usize {
    let mut size = 0;
    while size < enough
        && let Some(piece) = body.next().await
    {
        size += piece.unwrap().len();
    }
    size
}

/// The way out must not depend on somebody remembering it: a new table
/// fails here until it is either exported or left out with a reason.
#[tokio::test]
async fn every_table_is_exported_or_left_out_on_purpose() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let tables: Vec<String> = sqlx::query_scalar(
        "select table_name::text from information_schema.tables
         where table_schema = 'public' and table_type = 'BASE TABLE'",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap();
    let there: BTreeSet<&str> = tables.iter().map(String::as_str).collect();
    let known: BTreeSet<&str> = company_export::accounted_tables().into_iter().collect();
    assert_eq!(
        there.difference(&known).collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "new tables: add them to TABLES or LEFT_OUT in company_export.rs, and to docs/personvern.md"
    );
    assert_eq!(
        known.difference(&there).collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "tables that do not exist"
    );
}

/// The archive carries no key to anything. Bytes are covered by the rule in
/// the code (only hashes leave); this looks at the names of the rest.
#[tokio::test]
async fn no_exported_column_looks_like_a_secret() {
    let Some(scene) = Scene::new("Hemmelig AS").await else {
        return;
    };
    for (name, content) in scene.export().await {
        if !name.starts_with("tabeller/") {
            continue;
        }
        let content = String::from_utf8(content).unwrap();
        let header = content.lines().next().unwrap().to_lowercase();
        for word in [
            "session", "token", "secret", "hemmelig", "passord", "sealed", "nokkel",
        ] {
            assert!(!header.contains(word), "{name} has a column with «{word}»");
        }
    }
}

#[tokio::test]
async fn the_export_holds_everything_and_nothing_of_anyone_else() {
    let Some(scene) = Scene::new("Flytter AS").await else {
        return;
    };
    let pool = &scene.state.pool;
    let voucher = scene.post("Papir; penner", 500_00).await.unwrap();
    let receipt = b"%PDF-1.4 kvittering".to_vec();
    for name in [
        "Kvittering æøå.pdf",
        "kvittering ÆØÅ.pdf",
        "../../flykt.pdf",
    ] {
        // The same name twice but for the case, and one that would climb out.
        regnmed_db::add_attachment(
            pool,
            scene.company,
            voucher.id,
            name,
            "application/pdf",
            &receipt,
            "test",
        )
        .await
        .unwrap();
    }
    regnmed_db::create_party(
        pool,
        scene.company,
        "kunde",
        "=HYPERLINK(\"http://x\")",
        None,
        None,
    )
    .await
    .unwrap();
    let other = Scene::new("Naboen AS").await.unwrap();
    other.post("Naboens hemmelighet", 900_00).await.unwrap();

    let files = scene.export().await;
    let year = Utc::now().format("%Y");
    assert!(
        files.iter().any(|(n, c)| n.starts_with("saf-t/")
            && n.contains(&year.to_string())
            && c.len() > 500),
        "{:?}",
        files.keys()
    );
    let documents: BTreeSet<&str> = files
        .keys()
        .filter(|n| n.starts_with("dokumenter/"))
        .map(String::as_str)
        .collect();
    assert_eq!(documents.len(), 3, "{documents:?}");
    for d in &documents {
        assert!(
            d.starts_with(&format!("dokumenter/bilag/GL-{year}-00001/")),
            "{d}"
        );
        assert_eq!(files[*d], receipt);
    }
    let vouchers = text(&files, "tabeller/regnskap/voucher.csv");
    assert!(vouchers.contains("\"Papir; penner\""), "{vouchers}");
    let entries = text(&files, "tabeller/regnskap/entry.csv");
    assert_eq!(entries.lines().count(), 3, "{entries}");
    assert!(entries.contains(";-50000;"), "{entries}");
    assert!(text(&files, "tabeller/salg/party.csv").contains("'=HYPERLINK"));
    assert!(!files.contains_key("MANGLER.csv"));

    // Everything but the table of contents itself is in it, with its hash.
    let contents = text(&files, "INNHOLD.csv");
    assert_eq!(contents.lines().count(), files.len());
    for (name, content) in &files {
        if name != "INNHOLD.csv" {
            let hash: String = sha256(content).iter().map(|b| format!("{b:02x}")).collect();
            assert!(contents.contains(&hash), "{name}");
        }
    }
    for (name, content) in &files {
        let content = String::from_utf8_lossy(content);
        assert!(!content.contains(&other.company.to_string()), "{name}");
        assert!(!content.contains("Naboen"), "{name}");
    }

    let (_, log) = call(
        &scene.state,
        "GET",
        &scene.uri("/exports"),
        &scene.admin,
        None,
    )
    .await;
    let row = &log["exports"][0];
    assert_eq!(row["created_by"], "Ada Admin");
    assert_eq!(row["files"], files.len());
    assert_eq!(row["missing"], json!([]));
}

/// One lost object must not keep the customer from leaving with the rest —
/// and must not pass in silence.
#[tokio::test]
async fn a_document_that_cannot_be_read_is_named_not_hidden() {
    let Some(scene) = Scene::new("Mistet AS").await else {
        return;
    };
    let voucher = scene.post("Papir", 100_00).await.unwrap();
    sqlx::query(
        "insert into attachment (id, company_id, voucher_id, filename, content_type, byte_size,
                                 sha256, content, uploaded_by)
         values ($1, $2, $3, 'borte.pdf', 'application/pdf', 4, $4, null, 'test')",
    )
    .bind(Uuid::now_v7())
    .bind(scene.company)
    .bind(voucher.id)
    .bind(sha256(b"lost").to_vec())
    .execute(&scene.state.pool)
    .await
    .unwrap();
    let files = scene.export().await;
    assert!(text(&files, "MANGLER.csv").contains("borte.pdf"));
    assert!(text(&files, "tabeller/regnskap/entry.csv").contains(";10000;"));
    let log = company_export::log(&scene.state.pool, scene.company)
        .await
        .unwrap();
    let missing = log[0].missing.as_ref().unwrap();
    assert_eq!(missing.as_array().unwrap().len(), 1, "{missing}");
}

/// Bytes allocated now and at the most, so a test can hold the export to
/// what the API has room for.
struct Counting;
static NOW: AtomicI64 = AtomicI64::new(0);
static MOST: AtomicI64 = AtomicI64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size() as i64, Ordering::Relaxed) + layout.size() as i64;
        MOST.fetch_max(now, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size() as i64, Ordering::Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The API has 64 MB for everything it does. Documents are read ahead, by
/// several exports at once, and the first version of this took 750 MB.
#[tokio::test]
async fn large_exports_at_once_stay_within_the_memory_of_the_api() {
    if std::env::var_os("NEXTEST").is_none() {
        return; // the count is of the process, and nextest gives each test its own
    }
    let Some(scene) = Scene::new("Stor AS").await else {
        return;
    };
    scene.attach_large().await;
    let before = NOW.load(Ordering::Relaxed);
    MOST.store(before, Ordering::Relaxed);
    let one = || async { drain(&mut scene.export_stream().await, usize::MAX).await };
    let sizes = tokio::join!(one(), one(), one());
    assert!(sizes.0 > 72 << 20 && sizes.1 > 72 << 20 && sizes.2 > 72 << 20);
    let peak = (MOST.load(Ordering::Relaxed) - before) >> 20;
    assert!(peak < 24, "the exports took {peak} MB");
}

/// A receiver on a poor line holds its own share of the memory, not the
/// room the others need.
#[tokio::test]
async fn a_slow_receiver_does_not_hold_up_another_export() {
    let Some(scene) = Scene::new("Treg AS").await else {
        return;
    };
    scene.attach_large().await;
    let mut slow = scene.export_stream().await;
    // Well into the documents, then it takes nothing more.
    assert!(drain(&mut slow, 8 << 20).await >= 8 << 20);
    let other = async { drain(&mut scene.export_stream().await, usize::MAX).await };
    let size = tokio::time::timeout(Duration::from_secs(30), other)
        .await
        .expect("the other export waited for the slow receiver");
    assert!(size > 72 << 20);
    drop(slow);
}

/// The archive has every fødselsnummer in it, so it is the admin's alone —
/// and the way out works when the subscription has lapsed and when the
/// company is closed.
#[tokio::test]
async fn only_an_admin_exports_and_no_state_stops_them() {
    let Some(scene) = Scene::new("Sperret AS").await else {
        return;
    };
    for role in ["bokforing", "les", "ansatt"] {
        let token = scene.member(role).await;
        for path in ["/export", "/exports"] {
            let (status, _) = call(&scene.state, "GET", &scene.uri(path), &token, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{role} {path}");
        }
        let (status, _) = call(
            &scene.state,
            "POST",
            &scene.uri("/closure"),
            &token,
            Some(json!({ "closed": true, "note": "x" })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{role}");
    }
    let outsider = Scene::new("Fremmed AS").await.unwrap();
    let stranger = scene.idp.token("stranger|72", "Fremmed");
    for path in ["/export", "/exports", "/closure"] {
        let (status, _) = call(&scene.state, "GET", &scene.uri(path), &stranger, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    assert!(
        company_export::log(&scene.state.pool, scene.company)
            .await
            .unwrap()
            .is_empty(),
        "a refused export is not logged as one"
    );
    drop(outsider);

    sqlx::query("update company set created_at = now() - interval '120 days' where id = $1")
        .bind(scene.company)
        .execute(&scene.state.pool)
        .await
        .unwrap();
    let (status, _) = call(
        &scene.state,
        "POST",
        &scene.uri("/dimensions"),
        &scene.admin,
        Some(json!({ "kind": "avdeling", "code": "A", "name": "A" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the subscription is blocked");
    assert!(scene.export().await.contains_key("INNHOLD.csv"));

    let (status, body) = scene.close(true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(scene.export().await.contains_key("INNHOLD.csv"));
}

#[tokio::test]
async fn a_closed_company_takes_nothing_new_and_can_be_opened_again() {
    let Some(scene) = Scene::new("Avslutter AS").await else {
        return;
    };
    let pool = &scene.state.pool;
    scene.post("Før", 100_00).await.unwrap();
    regnmed_db::rotate_mail_address(pool, scene.company, "test")
        .await
        .unwrap();
    regnmed_db::subscription::open_coverage(
        pool,
        scene.company,
        "standard",
        Utc::now().date_naive() - Months::new(3),
        None,
        "test",
        "test",
    )
    .await
    .unwrap();
    // Due every month from before the closing: the nightly run would post.
    let start = Utc::now().date_naive() - Months::new(2);
    regnmed_db::create_asset(
        pool,
        scene.company,
        &regnmed_db::AssetDraft {
            name: "Maskin".into(),
            acquisition_date: start,
            cost_price_ore: 120_000_00,
            residual_value_ore: 0,
            lifetime_months: 60,
            balance_account: "1200".into(),
            depreciation_account: "6000".into(),
            depreciation_group: "d".into(),
            anskaffelse_voucher_id: None,
        },
        "test",
    )
    .await
    .unwrap();

    let (status, _) = call(
        &scene.state,
        "POST",
        &scene.uri("/closure"),
        &scene.admin,
        Some(json!({ "closed": true, "note": "  " })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a reason is required");
    sqlx::query(
        "insert into bank_connection (id, company_id, account_id, provider, bank_name, bban,
                                      session_id, external_account_id, valid_until, created_by)
         select gen_random_uuid(), company_id, id, 'test', 'Banken', '12345678903', 's', 'e', now() + interval '90 days', 'test'
         from account where company_id = $1 and number = '1920'",
    )
    .bind(scene.company)
    .execute(pool)
    .await
    .unwrap();
    let live = async || {
        regnmed_db::bank_feed::live_connections(pool, scene.company)
            .await
            .unwrap()
            .len()
    };
    assert_eq!(live().await, 1);
    let (status, body) = scene.close(true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(scene.close(true).await.0, StatusCode::BAD_REQUEST);

    let dimension = json!({ "kind": "avdeling", "code": "A", "name": "A" });
    let (status, body) = call(
        &scene.state,
        "POST",
        &scene.uri("/dimensions"),
        &scene.admin,
        Some(dimension.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        body["error"].as_str().unwrap().contains("avsluttet"),
        "{body}"
    );
    // The database refuses whoever comes around the guard.
    let refused = scene.post("Etter", 1_00).await.unwrap_err();
    assert!(format!("{refused:#}").contains("is closed"), "{refused:#}");
    // The nightly run passes the company by instead of failing on it.
    regnmed_db::depreciate_all(pool, Utc::now().date_naive())
        .await
        .unwrap();
    let logged: i64 = sqlx::query_scalar(
        "select count(*) from asset_depreciation d join asset a on a.id = d.asset_id
         where a.company_id = $1",
    )
    .bind(scene.company)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(logged, 0, "neither posted nor logged as a failure");

    // Nothing that costs money or receives documents goes on, or starts.
    assert_eq!(
        regnmed_db::mail_address(pool, scene.company).await.unwrap(),
        None
    );
    assert_eq!(live().await, 0, "the bank would have gone on answering");
    let ends: Option<NaiveDate> =
        sqlx::query_scalar("select valid_to from abonnement where company_id = $1")
            .bind(scene.company)
            .fetch_one(pool)
            .await
            .unwrap();
    assert!(ends.is_some(), "we would have gone on invoicing");
    for (path, body) in [
        ("/subscription", json!({ "plan": "standard" })),
        ("/inbox/settings/address", json!({})),
    ] {
        let (status, body) = call(
            &scene.state,
            "POST",
            &scene.uri(path),
            &scene.admin,
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
    }

    // Reading works, and the portal is told.
    let (status, _) = call(
        &scene.state,
        "GET",
        &scene.uri("/accounts"),
        &scene.admin,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, me) = call(&scene.state, "GET", "/me", &scene.admin, None).await;
    assert_eq!(me["companies"][0]["closed"], true);

    assert_eq!(scene.close(false).await.0, StatusCode::OK);
    scene.post("Igjen", 1_00).await.unwrap();
    let (status, _) = call(
        &scene.state,
        "POST",
        &scene.uri("/dimensions"),
        &scene.admin,
        Some(dimension),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let history = company_closure::history(pool, scene.company).await.unwrap();
    assert_eq!(
        history.iter().map(|h| h.closed).collect::<Vec<_>>(),
        [false, true]
    );
    assert!(
        sqlx::query("delete from company_closure where company_id = $1")
            .bind(scene.company)
            .execute(pool)
            .await
            .is_err(),
        "the history stays"
    );
}

/// What would go on outside regnmed is stopped by the user first.
#[tokio::test]
async fn a_running_subscription_or_ehf_reception_must_be_stopped_first() {
    let Some(scene) = Scene::new("Løper AS").await else {
        return;
    };
    let pool = &scene.state.pool;
    let subscription = format!("sub_{}", Uuid::new_v4());
    regnmed_db::subscription::save_stripe_subscription(
        pool,
        scene.company,
        &subscription,
        "price_x",
        "standard",
        "month",
        "active",
        "test",
    )
    .await
    .unwrap();
    regnmed_db::peppol_receive::record_decision(pool, scene.company, true, "test", None)
        .await
        .unwrap();
    let (_, state) = call(
        &scene.state,
        "GET",
        &scene.uri("/closure"),
        &scene.admin,
        None,
    )
    .await;
    let slugs: Vec<&str> = state["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs, ["subscription", "ehf_receiver"]);
    let (status, body) = scene.close(true).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("Si opp abonnementet")
    );

    regnmed_db::peppol_receive::record_decision(pool, scene.company, false, "test", None)
        .await
        .unwrap();
    regnmed_db::subscription::oppdater_stripe_status(
        pool,
        &subscription,
        "active",
        Some(Utc::now() + chrono::TimeDelta::days(20)),
    )
    .await
    .unwrap();
    let (status, body) = scene.close(true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // What was paid for by card is Stripe's to end, not ours.
    let open: bool =
        sqlx::query_scalar("select valid_to is null from abonnement where company_id = $1")
            .bind(scene.company)
            .fetch_one(pool)
            .await
            .unwrap();
    assert!(open);
}

/// Whoever has left is never invoiced again, whichever way the coverage
/// came to outlive the closing.
#[tokio::test]
async fn a_closed_company_is_not_billed() {
    let (Some(scene), Some(drift)) = (Scene::new("Sluttet AS").await, Scene::new("Drift AS").await)
    else {
        return;
    };
    let pool = &scene.state.pool;
    let person = scene.person().await;
    let day = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
    let invoices = async |month: NaiveDate| {
        regnmed_db::subscription::invoice_month(pool, drift.company, month, Some(scene.company))
            .await
            .unwrap()
            .len()
    };

    // A downgrade waits for 1 January when the company closes.
    regnmed_db::subscription::open_coverage(
        pool,
        scene.company,
        "standard",
        day(2026, 6, 1),
        None,
        "test",
        "test",
    )
    .await
    .unwrap();
    regnmed_db::subscription::change_plan(
        pool,
        Some(drift.company),
        scene.company,
        "standard",
        "basis",
        day(2026, 12, 13),
        "test",
        "test",
    )
    .await
    .unwrap();
    company_closure::close(
        pool,
        scene.company,
        "Slutter",
        person,
        "test",
        day(2026, 12, 13),
    )
    .await
    .unwrap();
    assert_eq!(invoices(day(2027, 1, 1)).await, 0, "January was billed");

    // Nor can the package be changed, which would open coverage without end.
    let (status, body) = call(
        &scene.state,
        "POST",
        &scene.uri("/subscription/change"),
        &scene.admin,
        Some(json!({ "plan": "basis" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // We had blocked it for not paying. The last payment does not restart
    // the subscription, not even after the company is opened again.
    sqlx::query(
        "insert into abonnement_oppfolging (id, company_id, aksjon, detail, created_at)
         values ($1, $2, 'sperret', 'test', now() - interval '1 day')",
    )
    .bind(Uuid::now_v7())
    .bind(scene.company)
    .execute(pool)
    .await
    .unwrap();
    let restored = async || {
        regnmed_db::subscription_follow_up::restore_if_paid(
            pool,
            drift.company,
            scene.company,
            day(2027, 2, 1),
        )
        .await
        .unwrap()
    };
    assert!(!restored().await, "restarted while closed");
    company_closure::reopen(pool, scene.company, "Tilbake", person, "test")
        .await
        .unwrap();
    assert!(!restored().await, "restarted without being asked");
}

/// A posting holds the chain head when it asks for a share of the company
/// row. Closing waits for it instead of locking the two against each other.
#[tokio::test]
async fn closing_waits_for_a_posting_under_way() {
    let Some(scene) = Scene::new("Samtidig AS").await else {
        return;
    };
    let pool = &scene.state.pool;
    let person = scene.person().await;
    let mut posting = pool.begin().await.unwrap();
    sqlx::query("select last_seq from chain_head where company_id = $1 for update")
        .bind(scene.company)
        .execute(&mut *posting)
        .await
        .unwrap();
    let today = Utc::now().date_naive();
    let closing = company_closure::close(pool, scene.company, "Slutter", person, "test", today);
    let finish = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        sqlx::query("select 1 from company where id = $1 for key share")
            .bind(scene.company)
            .execute(&mut *posting)
            .await
            .expect("the posting was cancelled");
        posting.commit().await.unwrap();
    };
    let (closed, ()) = tokio::join!(closing, finish);
    closed.unwrap();
}

/// Imported history older than our oldest code list has no SAF-T file. That
/// is said where the reader looks, and is not reported as data we lost.
#[tokio::test]
async fn a_year_without_saft_is_explained_and_not_missing() {
    let Some(scene) = Scene::new("Historie AS").await else {
        return;
    };
    regnmed_db::post_voucher(
        &scene.state.pool,
        scene.company,
        &VoucherDraft {
            journal_code: "GL".into(),
            voucher_date: NaiveDate::from_ymd_opt(2023, 5, 1).unwrap(),
            description: "Gammelt".into(),
            reverses: None,
            entries: vec![line("6800", 100_00), line("1920", -100_00)],
        },
        "test",
    )
    .await
    .unwrap();
    let files = scene.export().await;
    assert!(!files.contains_key("MANGLER.csv"));
    let readme = text(&files, "LES-MEG.txt");
    assert!(readme.contains("ingen SAF-T-fil for 2023,"), "{readme}");
    assert!(text(&files, "tabeller/regnskap/voucher.csv").contains("Gammelt"));
}

// Deleting a terminated company (docs/personvern.md §6).

/// Closes the company `days` ago and, unless None, has the notice sent
/// `notice` days ago. One transaction: the notice job of another test may
/// run meanwhile. At noon in Oslo: the clock counts Oslo dates, and late in
/// the evening `now()` minus 91 days is a day off across summer time.
async fn terminate(scene: &Scene, days: i32, notice: Option<i32>) {
    let closure = Uuid::now_v7();
    let person = scene.person().await;
    let mut tx = scene.state.pool.begin().await.unwrap();
    sqlx::query(
        "insert into company_closure (id, company_id, closed, note, person_id, created_by, created_at)
         values ($1, $2, true, 'Slutter', $3, 'test',
                 ((current_date - $4) + time '12:00') at time zone 'Europe/Oslo')",
    )
    .bind(closure)
    .bind(scene.company)
    .bind(person)
    .bind(days)
    .execute(&mut *tx)
    .await
    .unwrap();
    if let Some(notice) = notice {
        sqlx::query(
            "insert into company_deletion_notice (id, company_id, closure_id, recipient, sent_at)
             values ($1, $2, $3, 'post@slutter.example',
                     ((current_date - $4) + time '12:00') at time zone 'Europe/Oslo')",
        )
        .bind(Uuid::now_v7())
        .bind(scene.company)
        .bind(closure)
        .bind(notice)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

/// The tables that still have rows with the company's id.
async fn traces(scene: &Scene) -> BTreeSet<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "select table_name::text from information_schema.columns join information_schema.tables
             using (table_schema, table_name)
         where table_schema = 'public' and table_type = 'BASE TABLE' and column_name = 'company_id'",
    )
    .fetch_all(&scene.state.pool)
    .await
    .unwrap();
    let mut found = BTreeSet::new();
    for table in tables {
        let there: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "select exists (select 1 from \"{table}\" where company_id = $1)"
        )))
        .bind(scene.company)
        .fetch_one(&scene.state.pool)
        .await
        .unwrap();
        if there {
            found.insert(table);
        }
    }
    found
}

/// `clean_up` empties the queue of every company, also one another test is
/// about to look at. Held until dropped.
async fn removal_queue_alone(pool: &sqlx::PgPool) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('test removal_queue', 0))")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

/// Everything goes but the proof other companies need and what we must
/// keep, and the company beside it notices nothing.
#[tokio::test]
async fn a_terminated_company_is_deleted_and_its_neighbour_is_untouched() {
    let (Some(scene), Some(beside)) = (
        Scene::new("Slettes AS").await,
        Scene::new("Består AS").await,
    ) else {
        return;
    };
    let pool = &scene.state.pool;
    let shared = format!("samme bilag {}", Uuid::new_v4()).into_bytes();
    let own = format!("eget bilag {}", Uuid::new_v4()).into_bytes();
    for (s, documents) in [(&scene, vec![&shared, &own]), (&beside, vec![&shared])] {
        let voucher = s.post("Kjøp", 100_00).await.unwrap();
        for bytes in documents {
            regnmed_db::add_attachment(
                pool,
                s.company,
                voucher.id,
                "b.pdf",
                "application/pdf",
                bytes,
                "test",
            )
            .await
            .unwrap();
        }
    }
    // One integration both use, and one only the deleted company uses.
    let client = |what: &str| format!("{what}-{}", Uuid::new_v4());
    let (both, only) = (client("both"), client("only"));
    for (company, id) in [
        (scene.company, &both),
        (beside.company, &both),
        (scene.company, &only),
    ] {
        regnmed_db::grant_integration(pool, company, id, "Robot", None, "les", "test")
            .await
            .unwrap();
    }
    let person = scene.person().await;
    let chat = Uuid::now_v7();
    sqlx::query("insert into chat_conversation (id, company_id, name) values ($1, $2, 'Gruppe')")
        .bind(chat)
        .bind(scene.company)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "insert into chat_message (id, conversation_id, author_person_id, author_name, body)
         values ($1, $2, $3, 'Ada', 'Hei')",
    )
    .bind(Uuid::now_v7())
    .bind(chat)
    .bind(person)
    .execute(pool)
    .await
    .unwrap();
    // A filing for 2024, answered.
    let filing = Uuid::now_v7();
    sqlx::query(
        "insert into control_submission
             (id, company_id, fiscal_year, dialog_id, filename, sha256, size_bytes, created_by)
         values ($1, $2, 2024, gen_random_uuid(), 'saft.xml', repeat('a', 64), 1, 'Ada')",
    )
    .bind(filing)
    .bind(scene.company)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into control_submission_event (id, submission_id, kind, detail, created_by)
         values ($1, $2, 'failed', '7', 'Ada')",
    )
    .bind(Uuid::now_v7())
    .bind(filing)
    .execute(pool)
    .await
    .unwrap();
    // Terms accepted long before the customer left.
    sqlx::query(
        "insert into terms_acceptance (id, company_id, person_id, terms_sha256, accepted_by,
                                       accepted_at)
         values ($1, $2, $3, repeat('b', 64), 'Ada', now() - interval '8 years')",
    )
    .bind(Uuid::now_v7())
    .bind(scene.company)
    .bind(person)
    .execute(pool)
    .await
    .unwrap();
    regnmed_db::create_anchor_snapshot(pool).await.unwrap();
    let orgnumber: String = sqlx::query_scalar("select orgnr from company where id = $1")
        .bind(scene.company)
        .fetch_one(pool)
        .await
        .unwrap();
    terminate(&scene, 100, Some(40)).await;

    let _alone = removal_queue_alone(pool).await;
    company_deletion::delete(pool, scene.company).await.unwrap();

    let left = ["anchor_leaf", "company_deletion"].map(String::from);
    assert_eq!(traces(&scene).await, BTreeSet::from(left));
    let gone: i64 = sqlx::query_scalar(
        "select (select count(*) from company where id = $1)
              + (select count(*) from chat_message where conversation_id = $2)
              + (select count(*) from integration i join person p on p.id = i.person_id
                  where p.oidc_sub = $3)",
    )
    .bind(scene.company)
    .bind(chat)
    .bind(&only)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(gone, 0);
    let (status, _) = call(
        &scene.state,
        "GET",
        &scene.uri("/accounts"),
        &scene.admin,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The neighbour's books, anchors, document and robot are as before.
    assert_eq!(
        regnmed_db::verify_chain(pool, beside.company)
            .await
            .unwrap()
            .vouchers_checked,
        1
    );
    let anchors = regnmed_db::verify_company_anchors(pool, beside.company)
        .await
        .unwrap();
    assert!(anchors.problems.is_empty(), "{:?}", anchors.problems);
    assert_eq!(
        regnmed_db::verify_attachments(pool, beside.company)
            .await
            .unwrap(),
        1
    );
    let robots: i64 = sqlx::query_scalar(
        "select count(*) from integration i join person p on p.id = i.person_id where p.oidc_sub = $1",
    )
    .bind(&both)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(robots, 1);

    // The filing is kept word for word, five years after the year it is for.
    let kept: Vec<(String, Value, NaiveDate)> = sqlx::query_as(
        "select r.source, r.record, r.keep_until from deleted_company_record r
         join company_deletion d on d.id = r.deletion_id
         where d.company_id = $1 and r.source like 'control_submission%' order by r.source",
    )
    .bind(scene.company)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].1["filename"], "saft.xml");
    assert_eq!(kept[1].1["detail"], 7);
    for (_, _, until) in &kept {
        assert_eq!(*until, NaiveDate::from_ymd_opt(2029, 12, 31).unwrap());
    }
    assert!(
        sqlx::query("delete from deleted_company_record where record ->> 'id' = $1")
            .bind(filing.to_string())
            .execute(pool)
            .await
            .is_err(),
        "kept until its date"
    );
    assert!(
        sqlx::query("delete from company_deletion where company_id = $1")
            .bind(scene.company)
            .execute(pool)
            .await
            .is_err(),
        "that it was deleted is never forgotten"
    );

    // The agreement is kept from when it ended, however old it is.
    let agreement: bool = sqlx::query_scalar(
        "select r.keep_until = make_date(extract(year from d.terminated_on)::int + 5, 12, 31)
         from deleted_company_record r join company_deletion d on d.id = r.deletion_id
         where d.company_id = $1 and r.source = 'terms_acceptance'
           and r.record ->> 'terms_sha256' = repeat('b', 64)",
    )
    .bind(scene.company)
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(agreement);

    // Its documents are to be removed from the object store.
    let queued: i64 = sqlx::query_scalar("select count(*) from removal_queue where ref = $1")
        .bind(hex(&sha256(&own)))
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(queued, 1);

    // A former customer can come back.
    regnmed_db::create_company(pool, &orgnumber, "Slettes AS")
        .await
        .unwrap();
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The database holds the terms: 90 days, a notice 30 days old, no paid
/// period left, and still closed. And nothing else opens the books.
#[tokio::test]
async fn a_company_that_is_not_due_cannot_be_deleted() {
    let day = |n: i64| Utc::now().date_naive() + chrono::TimeDelta::days(n);
    // (closed days ago, notice days ago, coverage ends, reopened)
    for (closed, notice, covered_to, reopened) in [
        (None, None, None, false),
        (Some(90), Some(40), None, false),
        (Some(100), None, None, false),
        (Some(100), Some(30), None, false),
        (Some(100), Some(40), Some(None), false),
        (Some(100), Some(40), Some(Some(day(-90))), false),
        (Some(100), Some(40), None, true),
    ] {
        let Some(scene) = Scene::new("Venter AS").await else {
            return;
        };
        let pool = &scene.state.pool;
        scene.post("Kjøp", 100_00).await.unwrap();
        if let Some(to) = covered_to {
            regnmed_db::subscription::open_coverage(
                pool,
                scene.company,
                "standard",
                day(-200),
                to,
                "test",
                "test",
            )
            .await
            .unwrap();
        }
        if let Some(days) = closed {
            terminate(&scene, days, notice).await;
        }
        if reopened {
            assert_eq!(scene.close(false).await.0, StatusCode::OK);
        }
        let case = format!("{closed:?} {notice:?} {covered_to:?} {reopened}");
        let refused = company_deletion::delete(pool, scene.company)
            .await
            .unwrap_err();
        assert!(
            format!("{refused:#}").contains("not due"),
            "{case}: {refused:#}"
        );
        let vouchers: i64 =
            sqlx::query_scalar("select count(*) from voucher where company_id = $1")
                .bind(scene.company)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(vouchers, 1, "{case}");
    }

    // One company's deletion is over when its transaction is.
    let Some(scene) = Scene::new("Slettes AS").await else {
        return;
    };
    terminate(&scene, 91, Some(31)).await;
    let mut conn = scene.state.pool.acquire().await.unwrap();
    company_deletion::delete(&scene.state.pool, scene.company)
        .await
        .unwrap();
    let refused = sqlx::query("delete from voucher").execute(&mut *conn).await;
    assert!(refused.is_err(), "the books are open");
}

/// The guards ask about deletions, which the application role cannot read.
/// What it may delete, it still can.
#[tokio::test]
async fn the_application_role_still_deletes_a_time_entry() {
    let Some(scene) = Scene::new("Fører timer AS").await else {
        return;
    };
    let mut tx = scene.state.pool.begin().await.unwrap();
    let entry = Uuid::now_v7();
    sqlx::query(
        "insert into time_entry (id, company_id, person_id, dato, minutter, beskrivelse, created_by)
         values ($1, $2, $3, current_date, 60, '', 'test')",
    )
    .bind(entry)
    .bind(scene.company)
    .bind(scene.person().await)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("set local role regnmed_app")
        .execute(&mut *tx)
        .await
        .unwrap();
    let gone = sqlx::query("delete from time_entry where id = $1")
        .bind(entry)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(gone.rows_affected(), 1);
}

/// An answer that arrives while the company is being deleted is never lost:
/// the deletion fails and is done again, and then the answer is kept.
#[tokio::test]
async fn an_answer_that_arrives_during_the_deletion_is_kept() {
    let Some(scene) = Scene::new("Får svar AS").await else {
        return;
    };
    let pool = &scene.state.pool;
    let voucher = scene.post("Kjøp", 100_00).await.unwrap();
    let document = format!("bilag {}", Uuid::new_v4()).into_bytes();
    regnmed_db::add_attachment(
        pool,
        scene.company,
        voucher.id,
        "b.pdf",
        "application/pdf",
        &document,
        "test",
    )
    .await
    .unwrap();
    let filing = Uuid::now_v7();
    sqlx::query(
        "insert into control_submission
             (id, company_id, fiscal_year, dialog_id, filename, sha256, size_bytes, created_by)
         values ($1, $2, 2025, gen_random_uuid(), 'saft.xml', repeat('a', 64), 1, 'Ada')",
    )
    .bind(filing)
    .bind(scene.company)
    .execute(pool)
    .await
    .unwrap();
    terminate(&scene, 100, Some(40)).await;

    // Holds the deletion where it queues the document: after the filings
    // are copied, before anything is deleted.
    let mut hold = pool.begin().await.unwrap();
    let holder: i32 = sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(&mut *hold)
        .await
        .unwrap();
    sqlx::query("insert into removal_queue values ('document', $1)")
        .bind(hex(&sha256(&document)))
        .execute(&mut *hold)
        .await
        .unwrap();
    let deletion = {
        let (pool, company) = (pool.clone(), scene.company);
        tokio::spawn(async move { company_deletion::delete(&pool, company).await })
    };
    let mut waiting = false;
    for _ in 0..100 {
        waiting = sqlx::query_scalar(
            "select exists (select 1 from pg_stat_activity where $1 = any(pg_blocking_pids(pid)))",
        )
        .bind(holder)
        .fetch_one(pool)
        .await
        .unwrap();
        if waiting {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(waiting, "the deletion never got there");
    sqlx::query(
        "insert into control_submission_event (id, submission_id, kind, detail, created_by)
         values ($1, $2, 'failed', '7', 'Ada')",
    )
    .bind(Uuid::now_v7())
    .bind(filing)
    .execute(pool)
    .await
    .unwrap();
    hold.rollback().await.unwrap();
    assert!(
        deletion.await.unwrap().is_err(),
        "deleted without the answer"
    );

    company_deletion::delete(pool, scene.company).await.unwrap();
    let kept: i64 = sqlx::query_scalar(
        "select count(*) from deleted_company_record r
         join company_deletion d on d.id = r.deletion_id
         where d.company_id = $1 and r.source = 'control_submission_event'",
    )
    .bind(scene.company)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(kept, 1);
}

/// Both sides must be settled for every table and every guard, or the
/// nightly deletion fails for whoever has a row there.
#[tokio::test]
async fn every_table_and_guard_knows_about_deletion() {
    let idp = TestIdp::new();
    let Some(state) = test_state(&idp).await else {
        return;
    };
    let mut known = company_deletion::accounted_tables();
    let mut exported = company_export::accounted_tables();
    known.sort_unstable();
    exported.sort_unstable();
    exported.dedup();
    assert_eq!(
        known, exported,
        "new tables: decide in company_deletion.rs whether they are deleted (MORE) or not (UNTOUCHED)"
    );
    let unaware: Vec<String> = sqlx::query_scalar(
        "select distinct p.proname::text from pg_trigger t join pg_proc p on p.oid = t.tgfoid
         where not t.tgisinternal and t.tgtype & 8 > 0
           and p.prosrc not like '%deleting_company(tg_table_name)%' order by 1",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        unaware,
        ["company_deletion_when_due", "deleted_company_record_guard"],
        "a function that refuses DELETE must start like the others in migration 0150"
    );
}

/// What lies outside the database: a document another company still has is
/// left, and what cannot be removed now is tried again.
#[tokio::test]
async fn the_clean_up_leaves_what_is_in_use_and_keeps_what_failed() {
    let Some(scene) = Scene::new("Bruker AS").await else {
        return;
    };
    let pool = &scene.state.pool;
    let voucher = scene.post("Kjøp", 100_00).await.unwrap();
    let used = format!("i bruk {}", Uuid::new_v4()).into_bytes();
    regnmed_db::add_attachment(
        pool,
        scene.company,
        voucher.id,
        "b.pdf",
        "application/pdf",
        &used,
        "test",
    )
    .await
    .unwrap();
    let provider = format!("c_{}", Uuid::new_v4());
    for (kind, reference) in [
        ("document", hex(&sha256(&used))),
        ("peppol_company", provider.clone()),
    ] {
        sqlx::query("insert into removal_queue values ($1, $2)")
            .bind(kind)
            .bind(reference)
            .execute(pool)
            .await
            .unwrap();
    }
    // A customer who came back is found again at the provider, under the id
    // that was to be removed.
    let returned = format!("c_{}", Uuid::new_v4());
    sqlx::query("insert into removal_queue values ('peppol_company', $1)")
        .bind(&returned)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("insert into peppol_sender (company_id, provider_company_id) values ($1, $2)")
        .bind(scene.company)
        .bind(&returned)
        .execute(pool)
        .await
        .unwrap();
    let _alone = removal_queue_alone(pool).await;
    let (_, _, failed) = company_deletion::clean_up(pool, None).await.unwrap();
    assert!(failed.iter().any(|e| format!("{e:#}").contains(&provider)));
    assert!(!failed.iter().any(|e| format!("{e:#}").contains(&returned)));
    let waiting: Vec<String> =
        sqlx::query_scalar("select ref from removal_queue where ref = any($1)")
            .bind(vec![hex(&sha256(&used)), provider.clone(), returned])
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(waiting, [provider.as_str()]);
    assert_eq!(
        regnmed_db::verify_attachments(pool, scene.company)
            .await
            .unwrap(),
        1
    );
    sqlx::query("delete from removal_queue where ref = $1")
        .bind(provider)
        .execute(pool)
        .await
        .unwrap();
}

/// The admin sees the date, on the closing page and everywhere (terms §15.1).
#[tokio::test]
async fn the_portal_is_told_when_the_data_goes() {
    let Some(scene) = Scene::new("Slutter AS").await else {
        return;
    };
    let deletion = async || {
        let (_, body) = call(
            &scene.state,
            "GET",
            &scene.uri("/closure"),
            &scene.admin,
            None,
        )
        .await;
        body["deletion"].clone()
    };
    assert_eq!(deletion().await, Value::Null);
    assert_eq!(scene.close(true).await.0, StatusCode::OK);
    let body = deletion().await;
    let date = |v: &Value| v.as_str().unwrap().parse::<NaiveDate>().unwrap();
    assert_eq!(
        date(&body["deletes_on"]) - date(&body["terminated_on"]),
        chrono::TimeDelta::days(91)
    );
    let (_, me) = call(&scene.state, "GET", "/me", &scene.admin, None).await;
    assert_eq!(me["companies"][0]["deletes_on"], body["deletes_on"]);
}
