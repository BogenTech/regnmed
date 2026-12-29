use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use regnmed_core::Ore;
use regnmed_core::hash::{
    EntryHashInput, GENESIS_HASH, VoucherHashInput, chain_hash, truncate_to_micros,
};
use regnmed_core::voucher::VoucherDraft;
use sqlx::{PgPool, Row};
use uuid::Uuid;

#[derive(Debug)]
pub struct PostedVoucher {
    pub id: Uuid,
    pub fiscal_year: i32,
    pub voucher_number: i64,
    pub chain_seq: i64,
    pub hash: [u8; 32],
}

#[derive(Debug)]
pub struct ChainReport {
    pub vouchers_checked: i64,
}

/// Creates a company together with the genesis of its hash chain.
pub async fn create_company(pool: &PgPool, orgnumber: &str, name: &str) -> Result<Uuid> {
    let mut tx = pool.begin().await?;
    let id = Uuid::now_v7();
    sqlx::query("insert into company (id, orgnr, name) values ($1, $2, $3)")
        .bind(id)
        .bind(orgnumber)
        .bind(name)
        .execute(&mut *tx)
        .await?;
    sqlx::query("insert into chain_head (company_id, last_seq, last_hash) values ($1, 0, $2)")
        .bind(id)
        .bind(GENESIS_HASH.as_slice())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn find_company_by_orgnumber(pool: &PgPool, orgnumber: &str) -> Result<Option<Uuid>> {
    let row = sqlx::query("select id from company where orgnr = $1")
        .bind(orgnumber)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| r.get("id")))
}

pub async fn all_company_ids(pool: &PgPool) -> Result<Vec<Uuid>> {
    let rows = sqlx::query("select id from company order by created_at")
        .fetch_all(pool)
        .await?;
    Ok(rows.iter().map(|r| r.get("id")).collect())
}

pub async fn ensure_journal(
    pool: &PgPool,
    company_id: Uuid,
    code: &str,
    name: &str,
) -> Result<Uuid> {
    sqlx::query(
        "insert into journal (id, company_id, code, name) values ($1, $2, $3, $4)
         on conflict (company_id, code) do nothing",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(code)
    .bind(name)
    .execute(pool)
    .await?;
    let row = sqlx::query("select id from journal where company_id = $1 and code = $2")
        .bind(company_id)
        .bind(code)
        .fetch_one(pool)
        .await?;
    Ok(row.get("id"))
}

pub async fn ensure_account(
    pool: &PgPool,
    company_id: Uuid,
    number: &str,
    name: &str,
) -> Result<Uuid> {
    sqlx::query(
        "insert into account (id, company_id, number, name) values ($1, $2, $3, $4)
         on conflict (company_id, number) do nothing",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(number)
    .bind(name)
    .execute(pool)
    .await?;
    let row = sqlx::query("select id from account where company_id = $1 and number = $2")
        .bind(company_id)
        .bind(number)
        .fetch_one(pool)
        .await?;
    Ok(row.get("id"))
}

/// Posts a voucher in a single transaction:
///
/// 1. lock the company's chain head (`FOR UPDATE`), which serializes
///    postings per company — required for both the hash chain and gap-free
///    numbering;
/// 2. take the next voucher number from the counter (rolls back with the
///    transaction, so numbers stay gap-free);
/// 3. hash the voucher content against the previous hash (in Rust, via
///    regnmed-core's canonical serialization);
/// 4. append voucher + entries and advance the chain head.
///
/// The deferred database triggers re-check the double-entry balance at
/// commit, independently of the validation done here.
pub async fn post_voucher(
    pool: &PgPool,
    company_id: Uuid,
    draft: &VoucherDraft,
    created_by: &str,
) -> Result<PostedVoucher> {
    let mut tx = pool.begin().await?;
    let posted = post_voucher_in(&mut tx, company_id, draft, created_by).await?;
    tx.commit().await?;
    Ok(posted)
}

/// Konti for the computed tax. Created on demand like the rest of the
/// self-configuring chart — a company that never imports never sees them.
const REVERSE_CHARGE_OUTPUT: (&str, &str) =
    ("2701", "Beregnet mva, omvendt avgiftsplikt og innførsel");
const REVERSE_CHARGE_DEDUCTION: (&str, &str) = (
    "2711",
    "Fradrag beregnet mva, omvendt avgiftsplikt og innførsel",
);

/// Adds the avgiftsposteringer for reverse-charge / import basis lines,
/// or `None` when the voucher has none (the overwhelmingly common case,
/// and then this costs one match over the entries and no query at all).
///
/// The rate is the one valid on the VOUCHER DATE, from the same dated
/// table the spesifikasjon uses — so the ledger and the melding compute
/// the same amount from the same source, which is the whole point.
async fn expand_reverse_charge(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    draft: &VoucherDraft,
) -> Result<Option<VoucherDraft>> {
    use regnmed_core::vat::{Direction, direction};
    let treffer = |e: &regnmed_core::voucher::EntryDraft| {
        matches!(
            e.vat_code.as_deref().map_or(Direction::None, direction),
            Direction::ReverseChargeDeductible | Direction::ReverseChargeNonDeductible
        )
    };
    if !draft.entries.iter().any(treffer) {
        return Ok(None);
    }
    let mut entries = Vec::with_capacity(draft.entries.len() + 2);
    for entry in &draft.entries {
        entries.push(entry.clone());
        if !treffer(entry) {
            continue;
        }
        let code = entry.vat_code.as_deref().unwrap_or_default();
        let rate_bp: i64 = sqlx::query_scalar::<_, i32>(
            "select r.rate_bp from vat_code c
             join vat_rate r on r.rate_class = c.rate_class
             where c.code = $1 and r.valid_from <= $2
             order by r.valid_from desc limit 1",
        )
        .bind(code)
        .bind(draft.voucher_date)
        .fetch_optional(&mut **tx)
        .await?
        .map(i64::from)
        .with_context(|| {
            format!(
                "ingen mva-sats for kode {code} per {} — satsregisteret må dekke datoen",
                draft.voucher_date
            )
        })?;
        entries.extend(regnmed_core::vat::reverse_charge_entries(
            entry,
            rate_bp,
            REVERSE_CHARGE_OUTPUT.0,
            REVERSE_CHARGE_DEDUCTION.0,
        ));
    }
    for (number, name) in [REVERSE_CHARGE_OUTPUT, REVERSE_CHARGE_DEDUCTION] {
        sqlx::query(
            "insert into account (id, company_id, number, name) values ($1, $2, $3, $4)
             on conflict (company_id, number) do nothing",
        )
        .bind(Uuid::now_v7())
        .bind(company_id)
        .bind(number)
        .bind(name)
        .execute(&mut **tx)
        .await?;
    }
    Ok(Some(VoucherDraft {
        entries,
        journal_code: draft.journal_code.clone(),
        voucher_date: draft.voucher_date,
        description: draft.description.clone(),
        reverses: draft.reverses,
    }))
}

/// Transaction-taking variant, so callers (e.g. invoice issuing) can make
/// the posting atomic with their own writes — gap-free counters on both
/// sides survive a rollback together.
pub async fn post_voucher_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    draft: &VoucherDraft,
    created_by: &str,
) -> Result<PostedVoucher> {
    draft.validate()?;

    // VAT codes need a VAT registration on the voucher's date (mval.
    // § 15-11: only a registered seller charges output VAT; § 8-1: only a
    // registered buyer deducts input VAT). Checked HERE, in the one
    // posting path, so the inbox, manual vouchers and the cash
    // settlement cannot side-step it the way they did while only the
    // invoice, quote and expense paths asked (#99). Two exceptions:
    // imported history (IMP — its registration predates regnmed, and the
    // source file is its evidence) and a reversal (it undoes a posting
    // that was checked when it was made, possibly before deregistering).
    if draft.journal_code != "IMP"
        && draft.reverses.is_none()
        && let Some(code) = draft
            .entries
            .iter()
            .filter_map(|e| e.vat_code.as_deref())
            .find(|c| crate::settings::requires_vat_registration(c))
    {
        let reg =
            crate::settings::registrering_on(&mut **tx, company_id, draft.voucher_date).await?;
        ensure!(
            reg.vat_registered,
            "selskapet var ikke mva-registrert {} og kan ikke bruke mva-kode {code} — \
             fjern mva-koden, eller oppdater registreringsstatusen under \
             firmaopplysninger hvis selskapet faktisk er registrert",
            draft.voucher_date
        );
    }

    // Omvendt avgiftsplikt / innførsel: the buyer's own computed tax has
    // to reach the hovedbok (#82, bokføringsforskriften §3-1 nr. 8) —
    // before this it existed only as a number in the report, while the
    // mva-melding claimed to report a BOOKED amount. Expanded HERE, in
    // the posting transaction, so no path in or out of the ledger can
    // forget it, and so the added entries are hashed with the rest of
    // the voucher. Both shapes net to zero, so a draft that balanced
    // still balances.
    let expanded = expand_reverse_charge(tx, company_id, draft).await?;
    let draft = expanded.as_ref().unwrap_or(draft);

    // Ajourhold: locked periods reject postings — corrections go in an
    // open period as reversing vouchers. The database trigger re-checks
    // this at insert, independently.
    let lock: Option<chrono::NaiveDate> = sqlx::query_scalar("select current_period_lock($1)")
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await?;
    if let Some(lock) = lock
        && draft.voucher_date <= lock
    {
        // Every posting path hands this to the person who tried, so it is
        // Norwegian like any other text a user reads.
        bail!(
            "Perioden er låst til og med {}, så et bilag datert {} kan ikke føres. \
             En rettelse føres i en åpen periode.",
            crate::period::display_date(lock),
            crate::period::display_date(draft.voucher_date)
        );
    }

    let head =
        sqlx::query("select last_seq, last_hash from chain_head where company_id = $1 for update")
            .bind(company_id)
            .fetch_optional(&mut **tx)
            .await?
            .context("company has no chain head — was it created with create_company?")?;
    let last_seq: i64 = head.get("last_seq");
    let prev_hash = to_hash32(head.get("last_hash"))?;

    let journal_id: Uuid =
        sqlx::query("select id from journal where company_id = $1 and code = $2")
            .bind(company_id)
            .bind(&draft.journal_code)
            .fetch_optional(&mut **tx)
            .await?
            .with_context(|| format!("unknown journal '{}' for this company", draft.journal_code))?
            .get("id");

    // Which fiscal year the bilag belongs to — the assumption (calendar
    // year) lives in one place, see regnmed-core::fiscal_year and
    // docs/regelverk.md.
    let fiscal_year = regnmed_core::fiscal_year::of(draft.voucher_date);
    let voucher_number: i64 = sqlx::query(
        "insert into voucher_counter (journal_id, fiscal_year, last_number) values ($1, $2, 1)
         on conflict (journal_id, fiscal_year)
         do update set last_number = voucher_counter.last_number + 1
         returning last_number",
    )
    .bind(journal_id)
    .bind(fiscal_year)
    .fetch_one(&mut **tx)
    .await?
    .get("last_number");

    // Resolve account numbers and reskontro parties up front so a typo
    // fails the whole voucher with a clear message instead of a
    // foreign-key error. Reskontro rule: accounts flagged with a
    // reskontro kind require a party of that kind; other accounts refuse
    // parties. Dimension rule: a referenced dimension must exist and be
    // ACTIVE — an avsluttet prosjekt rejects new postings like a locked
    // period (corrections go via open projects).
    let mut account_ids: Vec<Uuid> = Vec::with_capacity(draft.entries.len());
    let mut party_ids: Vec<Option<Uuid>> = Vec::with_capacity(draft.entries.len());
    let mut dimension_ids: Vec<(Option<Uuid>, Option<Uuid>)> =
        Vec::with_capacity(draft.entries.len());
    // Looked up once per voucher, not once per line: an open-items
    // migration posts 5 000 lines on one account across ~2 000 parties,
    // and a query per line was most of its 12 s (2026-11-09).
    let mut accounts: std::collections::HashMap<&str, (Uuid, Option<String>)> =
        std::collections::HashMap::new();
    let mut parties: std::collections::HashMap<&str, (Uuid, String)> =
        std::collections::HashMap::new();
    for (i, entry) in draft.entries.iter().enumerate() {
        // Valuta sanity: the NOK amount is authoritative, but it must
        // agree with cent × kurs within 1 kr — anything larger is a
        // unit mistake (kurs off by a power of ten), not rounding. The
        // kurs has six decimals, so half its last digit times the amount
        // is rounding too: it passes 1 kr above 2 million units (JPY, ISK).
        if let Some(currency) = &entry.currency {
            let expected =
                regnmed_core::currency::nok_ore(currency.amount_cent, currency.rate_micro);
            let tolerance = 1_00.max(currency.amount_cent.abs() / 2_000_000 + 1);
            if (entry.amount.0 - expected).abs() > tolerance {
                bail!(
                    "entry line {}: {} {} à kurs {} tilsier {} øre, men beløpet er {} øre — \
                     sjekk enhetene (cent / mikro-NOK)",
                    i + 1,
                    currency.amount_cent,
                    currency.code,
                    regnmed_core::currency::rate_str(currency.rate_micro),
                    expected,
                    entry.amount.0
                );
            }
        }
        let department_id =
            resolve_dimension(tx, company_id, i, "avdeling", &entry.department).await?;
        let project_id = resolve_dimension(tx, company_id, i, "prosjekt", &entry.project).await?;
        dimension_ids.push((department_id, project_id));
        let (account_id, subledger_kind) = match accounts.get(entry.account_number.as_str()) {
            Some(found) => found.clone(),
            None => {
                let account = sqlx::query(
                    "select id, reskontro_kind from account
                     where company_id = $1 and number = $2 and active",
                )
                .bind(company_id)
                .bind(&entry.account_number)
                .fetch_optional(&mut **tx)
                .await?
                .with_context(|| {
                    format!(
                        "linje {}: konto {} finnes ikke i kontoplanen, eller er ikke aktiv",
                        i + 1,
                        entry.account_number
                    )
                })?;
                let found: (Uuid, Option<String>) =
                    (account.get("id"), account.get("reskontro_kind"));
                accounts.insert(&entry.account_number, found.clone());
                found
            }
        };
        account_ids.push(account_id);

        let party_id = match (&subledger_kind, &entry.party_no) {
            (Some(kind), Some(party_no)) => {
                let (party_id, party_kind) = match parties.get(party_no.as_str()) {
                    Some(found) => found.clone(),
                    None => {
                        let party = sqlx::query(
                            "select id, kind from party where company_id = $1 and party_no = $2",
                        )
                        .bind(company_id)
                        .bind(party_no)
                        .fetch_optional(&mut **tx)
                        .await?
                        .with_context(|| format!("entry line {}: no party {party_no}", i + 1))?;
                        let found: (Uuid, String) = (party.get("id"), party.get("kind"));
                        parties.insert(party_no, found.clone());
                        found
                    }
                };
                if &party_kind != kind {
                    bail!(
                        "entry line {}: party {party_no} is a {party_kind}, but account {} is a {kind}-reskontro account",
                        i + 1,
                        entry.account_number
                    );
                }
                Some(party_id)
            }
            (Some(kind), None) => bail!(
                "entry line {}: account {} is a {kind}-reskontro account and requires a party",
                i + 1,
                entry.account_number
            ),
            (None, Some(_)) => bail!(
                "entry line {}: account {} is not a reskontro account — remove the party",
                i + 1,
                entry.account_number
            ),
            (None, None) => None,
        };
        party_ids.push(party_id);
    }

    let chain_seq = last_seq + 1;
    let created_at = truncate_to_micros(Utc::now());
    let voucher_id = Uuid::now_v7();

    let hash_input = VoucherHashInput {
        hash_version: regnmed_core::hash::HASH_VERSION_CURRENT,
        company_id,
        chain_seq,
        journal_code: draft.journal_code.clone(),
        fiscal_year,
        voucher_number,
        voucher_date: draft.voucher_date,
        description: draft.description.clone(),
        reverses: draft.reverses,
        created_by: created_by.to_string(),
        created_at,
        entries: draft
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| EntryHashInput {
                line_no: (i + 1) as i32,
                account_number: e.account_number.clone(),
                amount: e.amount,
                vat_code: none_if_empty(&e.vat_code),
                description: none_if_empty(&e.description),
                party_no: none_if_empty(&e.party_no),
                department: none_if_empty(&e.department),
                project: none_if_empty(&e.project),
                currency: e.currency.clone(),
            })
            .collect(),
    };
    let hash = chain_hash(&prev_hash, &hash_input);

    sqlx::query(
        "insert into voucher (id, company_id, journal_id, fiscal_year, voucher_number,
                              voucher_date, description, reverses_voucher_id, created_by,
                              created_at, chain_seq, prev_hash, hash, hash_version)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(voucher_id)
    .bind(company_id)
    .bind(journal_id)
    .bind(fiscal_year)
    .bind(voucher_number)
    .bind(draft.voucher_date)
    .bind(&draft.description)
    .bind(draft.reverses)
    .bind(created_by)
    .bind(created_at)
    .bind(chain_seq)
    .bind(prev_hash.as_slice())
    .bind(hash.as_slice())
    .bind(regnmed_core::hash::HASH_VERSION_CURRENT)
    .execute(&mut **tx)
    .await?;

    for (i, (((entry, account_id), party_id), dims)) in draft
        .entries
        .iter()
        .zip(&account_ids)
        .zip(&party_ids)
        .zip(&dimension_ids)
        .enumerate()
    {
        sqlx::query(
            "insert into entry (id, voucher_id, line_no, account_id, amount_ore, vat_code,
                                description, party_id, avdeling_id, prosjekt_id,
                                valuta, valutabelop_cent, kurs_micro)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        )
        .bind(Uuid::now_v7())
        .bind(voucher_id)
        .bind((i + 1) as i32)
        .bind(account_id)
        .bind(entry.amount.0)
        .bind(none_if_empty(&entry.vat_code))
        .bind(none_if_empty(&entry.description))
        .bind(party_id)
        .bind(dims.0)
        .bind(dims.1)
        .bind(entry.currency.as_ref().map(|v| v.code.clone()))
        .bind(entry.currency.as_ref().map(|v| v.amount_cent))
        .bind(entry.currency.as_ref().map(|v| v.rate_micro))
        .execute(&mut **tx)
        .await?;
    }

    sqlx::query("update chain_head set last_seq = $2, last_hash = $3 where company_id = $1")
        .bind(company_id)
        .bind(chain_seq)
        .bind(hash.as_slice())
        .execute(&mut **tx)
        .await?;

    Ok(PostedVoucher {
        id: voucher_id,
        fiscal_year,
        voucher_number,
        chain_seq,
        hash,
    })
}

/// Re-walks a company's entire voucher chain from the genesis hash,
/// re-hashing every voucher from its stored business content and checking
/// both the link (prev_hash) and the content (hash) at every step, and
/// finally comparing the result against the chain head.
pub async fn verify_chain(pool: &PgPool, company_id: Uuid) -> Result<ChainReport> {
    // Walked in pages, with one entry query per page: one query per
    // voucher made a 20 000-voucher company take seconds, and loading the
    // whole ledger at once would not fit the 64 MB container.
    const PAGE: i64 = 1000;
    let mut prev = GENESIS_HASH;
    let mut checked: i64 = 0;
    let mut after_seq: i64 = 0;
    loop {
        let vouchers = sqlx::query(
            "select v.id, v.chain_seq, v.fiscal_year, v.voucher_number, v.voucher_date,
                    v.description, v.reverses_voucher_id, v.created_by, v.created_at,
                    v.prev_hash, v.hash, v.hash_version, j.code as journal_code
             from voucher v
             join journal j on j.id = v.journal_id
             where v.company_id = $1 and v.chain_seq > $2
             order by v.chain_seq
             limit $3",
        )
        .bind(company_id)
        .bind(after_seq)
        .bind(PAGE)
        .fetch_all(pool)
        .await?;
        if vouchers.is_empty() {
            break;
        }
        let ids: Vec<Uuid> = vouchers.iter().map(|r| r.get("id")).collect();
        let entry_rows = sqlx::query(
            "select e.voucher_id, e.line_no, a.number as account_number, e.amount_ore, e.vat_code,
                    e.description, p.party_no,
                    da.code as avdeling, dp.code as prosjekt,
                    e.valuta, e.valutabelop_cent, e.kurs_micro
             from entry e
             join account a on a.id = e.account_id
             left join party p on p.id = e.party_id
             left join dimension da on da.id = e.avdeling_id
             left join dimension dp on dp.id = e.prosjekt_id
             where e.voucher_id = any($1)
             order by e.voucher_id, e.line_no",
        )
        .bind(&ids)
        .fetch_all(pool)
        .await?;
        let mut entries: std::collections::HashMap<Uuid, Vec<EntryHashInput>> =
            std::collections::HashMap::with_capacity(ids.len());
        for e in &entry_rows {
            entries
                .entry(e.get("voucher_id"))
                .or_default()
                .push(EntryHashInput {
                    line_no: e.get("line_no"),
                    account_number: e.get("account_number"),
                    amount: Ore(e.get("amount_ore")),
                    vat_code: e.get("vat_code"),
                    description: e.get("description"),
                    party_no: e.get("party_no"),
                    department: e.get("avdeling"),
                    project: e.get("prosjekt"),
                    currency: e.get::<Option<String>, _>("valuta").map(|currency| {
                        regnmed_core::currency::Currency {
                            code: currency,
                            amount_cent: e.get::<Option<i64>, _>("valutabelop_cent").unwrap_or(0),
                            rate_micro: e.get::<Option<i64>, _>("kurs_micro").unwrap_or(0),
                        }
                    }),
                });
        }

        for row in &vouchers {
            let id: Uuid = row.get("id");
            let chain_seq: i64 = row.get("chain_seq");
            let stored_prev = to_hash32(row.get("prev_hash"))?;
            let stored_hash = to_hash32(row.get("hash"))?;

            if stored_prev != prev {
                bail!(
                    "chain broken at seq {chain_seq} (voucher {id}): \
                     stored prev_hash does not match the previous voucher's hash"
                );
            }

            let input = VoucherHashInput {
                hash_version: row.get("hash_version"),
                company_id,
                chain_seq,
                journal_code: row.get("journal_code"),
                fiscal_year: row.get("fiscal_year"),
                voucher_number: row.get("voucher_number"),
                voucher_date: row.get("voucher_date"),
                description: row.get("description"),
                reverses: row.get("reverses_voucher_id"),
                created_by: row.get("created_by"),
                created_at: row.get::<DateTime<Utc>, _>("created_at"),
                entries: entries.remove(&id).unwrap_or_default(),
            };

            if chain_hash(&prev, &input) != stored_hash {
                bail!(
                    "content tampered at seq {chain_seq} (voucher {id}): \
                     recomputed hash does not match the stored hash"
                );
            }
            prev = stored_hash;
            after_seq = chain_seq;
            checked += 1;
        }
    }

    let head = sqlx::query("select last_seq, last_hash from chain_head where company_id = $1")
        .bind(company_id)
        .fetch_optional(pool)
        .await?
        .context("company has no chain head")?;
    let last_seq: i64 = head.get("last_seq");
    let last_hash = to_hash32(head.get("last_hash"))?;

    if last_seq != checked {
        bail!("chain head is at seq {last_seq} but {checked} vouchers exist");
    }
    if last_hash != prev {
        bail!("chain head hash does not match the last voucher's hash");
    }

    Ok(ChainReport {
        vouchers_checked: checked,
    })
}

/// A referenced dimension must exist and be ACTIVE — an avsluttet
/// prosjekt/avdeling rejects new postings like a locked period.
async fn resolve_dimension(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    line_index: usize,
    kind: &str,
    code: &Option<String>,
) -> Result<Option<Uuid>> {
    let Some(code) = code else {
        return Ok(None);
    };
    let row = sqlx::query(
        "select id, active from dimension where company_id = $1 and kind = $2 and code = $3",
    )
    .bind(company_id)
    .bind(kind)
    .bind(code)
    .fetch_optional(&mut **tx)
    .await?
    .with_context(|| format!("entry line {}: no {kind} with code {code}", line_index + 1))?;
    if !row.get::<bool, _>("active") {
        bail!(
            "entry line {}: {kind} {code} is avsluttet — post on an open {kind}",
            line_index + 1
        );
    }
    Ok(Some(row.get("id")))
}

fn none_if_empty(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn to_hash32(bytes: Vec<u8>) -> Result<[u8; 32]> {
    bytes.try_into().ok().context("stored hash is not 32 bytes")
}
