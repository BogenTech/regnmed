//! Shared harness for the API integration tests: a local "IdP" (fresh
//! RSA key published as a JWKS, exactly as a real issuer would) and app
//! state against the dev database. Requires DATABASE_URL (tests skip
//! otherwise).
#![allow(dead_code)]

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::PrivateKey;
use rsa::pkcs1::EncodeRsaPrivateKey;
use rsa::traits::PublicKeyParts;
use serde_json::json;
use uuid::Uuid;

use regnmed_api::AppState;
use regnmed_api::auth::Verifier;

pub const ISSUER: &str = "https://id.test.invalid";
pub const AUDIENCE: &str = "regnmed";
pub const KID: &str = "test-key-1";

pub struct TestIdp {
    pub encoding_key: EncodingKey,
    pub jwks: JwkSet,
}

impl TestIdp {
    pub fn new() -> Self {
        let private = PrivateKey::new(&mut rand::rng(), 2048).expect("generate RSA key");
        let pem = private
            .to_pkcs1_pem(rsa::pkcs1::LineEnding::LF)
            .expect("encode PEM");
        let encoding_key = EncodingKey::from_rsa_pem(pem.as_bytes()).expect("load PEM");

        let jwks: JwkSet = serde_json::from_value(json!({
            "keys": [{
                "kty": "RSA",
                "use": "sig",
                "alg": "RS256",
                "kid": KID,
                "n": URL_SAFE_NO_PAD.encode(private.n_bytes()),
                "e": URL_SAFE_NO_PAD.encode(private.e_bytes()),
            }]
        }))
        .expect("build JWKS");

        Self { encoding_key, jwks }
    }

    pub fn token(&self, sub: &str, name: &str) -> String {
        self.token_for(sub, name, AUDIENCE, None)
    }

    /// A token for another audience, issued to a named program.
    pub fn token_for(&self, sub: &str, name: &str, aud: &str, client: Option<&str>) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(KID.to_string());
        let exp = chrono::Utc::now().timestamp() + 3600;
        let claims = json!({
            "iss": ISSUER,
            "aud": aud,
            "client_id": client,
            "sub": sub,
            "name": name,
            "email": format!("{}@test.invalid", sub.replace('|', ".")),
            "exp": exp,
        });
        encode(&header, &claims, &self.encoding_key).expect("sign token")
    }
}

pub async fn test_state(idp: &TestIdp) -> Option<AppState> {
    dotenvy::dotenv().ok();
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping: DATABASE_URL not set");
        return None;
    };
    let pool = regnmed_db::connect(&url).await.expect("connect to dev db");
    regnmed_db::MIGRATOR.run(&pool).await.expect("migrate");

    let verifier = Verifier::from_jwks(ISSUER, Some(AUDIENCE.into()), idp.jwks.clone());
    // The mail rail is exercised by tests that spawn their own
    // nats-server and rebuild the state with a connected context.
    Some(AppState {
        pool,
        verifier: Arc::new(verifier),
        mailq: None,
        rate: Default::default(),
        stripe: None,
        ops_orgnumber: None,
        portal_base: None,
        glugg_url: Some("https://meet.example".into()),
        // A fixed test key: the sealing is exercised for real, and a
        // test that needs the rail OFF rebuilds the state without it.
        sealing_key: Some(
            regnmed_core::secret::SealingKey::from_hex(
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            )
            .unwrap(),
        ),
        // Provisioning is OFF in tests: the agent endpoint must work
        // with a client_id the caller supplies, which is the path that
        // does not depend on another service being up.
        regnid: None,
        amelding: None,
        shareholder_return: None,
        tax_card: None,
        garnishment: None,
        sick_pay: None,
        deadlines: None,
        contractor_payments: None,
        control_submission: None,
        bank_feed: None,
        peppol_webhook_secret: None,
        system_user: None,
        idporten: None,
    })
}

#[allow(unused_imports)] // each test binary uses one or both
pub use regnmed_db::test_support::{unique_orgnumber, valid_orgnumber};

/// Gives a test company the master data a salgsdokument legally needs
/// (bokføringsforskriften §5-1-2, #81): an address, and a recorded
/// registration status. Tests that ISSUE INVOICES need this; tests that
/// only post vouchers do not. Onboarding through `POST /companies` does
/// it from Enhetsregisteret — this is the shortcut for fixtures that
/// call `create_company` directly.
pub async fn make_invoiceable(pool: &sqlx::PgPool, company_id: Uuid) {
    regnmed_db::update_company_settings(
        pool,
        company_id,
        Some("Storgata 1, 0155 Oslo"),
        None,
        Some("AS"),
        None,
        None,
    )
    .await
    .unwrap();
    regnmed_db::record_registrering(
        pool,
        company_id,
        chrono::NaiveDate::from_ymd_opt(2000, 1, 1).unwrap(),
        regnmed_db::Registrering {
            vat_registered: true,
            business_registered: true,
        },
        "manuell",
        Some("testfixtur"),
        "test",
    )
    .await
    .unwrap();
}

/// The buyer's half of the same requirement: §5-1-2 wants an address for
/// BOTH parties, so a fixture that issues an invoice needs one on the
/// kunde too. Call after the parties exist.
pub async fn give_parties_address(pool: &sqlx::PgPool, company_id: Uuid) {
    sqlx::query(
        "update party set address = 'Lilleveien 3, 5003 Bergen'
         where company_id = $1 and (address is null or address = '')",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .unwrap();
}

/// A real `nats-server` with JetStream on an ephemeral port, for the mail
/// rail tests. None (test skips) without the binary on PATH.
pub struct NatsServer {
    child: std::process::Child,
    pub url: String,
    dir: std::path::PathBuf,
}

impl Drop for NatsServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

pub async fn start_nats() -> Option<NatsServer> {
    let dir = std::env::temp_dir().join(format!("regnmed-nats-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).ok()?;
    let port = free_port();
    let child = match std::process::Command::new("nats-server")
        // The port was probed on loopback, so listen there only.
        .args(["-js", "-a", "127.0.0.1", "-p", &port.to_string(), "-sd"])
        .arg(&dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => {
            eprintln!("skipping: nats-server not found on PATH");
            return None;
        }
    };
    let url = format!("nats://127.0.0.1:{port}");
    let server = NatsServer { child, url, dir };
    // A loaded machine can take many seconds to start a JetStream server.
    for _ in 0..300 {
        if regnmed_api::mailq::connect(&server.url, None, None)
            .await
            .is_ok()
        {
            return Some(server);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("nats-server did not come up");
}
