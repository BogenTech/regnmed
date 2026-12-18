//! Org numbers for the integration tests of this and the other crates. No
//! binary calls this.
//!
//! The tests share one database and each draws random 9-digit org numbers,
//! so a draw now and then matches a company another test already made, and
//! `create_company` fails on `company_orgnr_key`. These functions ask the
//! database before handing a number out.

use sqlx::Connection;

/// A random org number no company or firm in the test database has.
pub fn unique_orgnumber() -> String {
    draw(|_| true)
}

/// The same, MOD11-valid: onboarding and the a-melding refuse anything else.
pub fn valid_orgnumber() -> String {
    draw(regnmed_core::orgnumber::is_valid)
}

// shortcut: check-then-use, so two tests drawing the same number in the same
// moment still collide (about one in 10^9 per pair); reserve in the database
// if that is ever seen.
fn draw(accept: fn(&str) -> bool) -> String {
    loop {
        let n = u32::from_be_bytes(uuid::Uuid::new_v4().as_bytes()[..4].try_into().unwrap());
        let candidate = format!("{:09}", u64::from(n) % 1_000_000_000);
        if accept(&candidate) && !taken(&candidate) {
            return candidate;
        }
    }
}

/// Without `DATABASE_URL` nothing is taken: the tests that need one skip.
fn taken(orgnumber: &str) -> bool {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        return false;
    };
    // The callers are async tests, and a runtime cannot block on itself.
    std::thread::scope(|s| {
        s.spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let mut conn = sqlx::PgConnection::connect(&url)
                        .await
                        .expect("connect to the test database");
                    sqlx::query_scalar::<_, bool>(
                        "select exists (select 1 from company where orgnr = $1)
                             or exists (select 1 from firm where orgnr = $1)",
                    )
                    .bind(orgnumber)
                    .fetch_one(&mut conn)
                    .await
                    .expect("look up the org number")
                })
        })
        .join()
        .unwrap()
    })
}
