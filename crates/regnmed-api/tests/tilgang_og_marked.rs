//! Who may do what: access, members, oppdrag, marketplace, subscription.
//!
//! One binary for several test files: each tests/*.rs links separately,
//! and 33 of them held a single test. nextest runs every test in its own
//! process regardless, so the grouping costs no parallelism.

mod common;

#[path = "grupper/access.rs"]
mod access;
#[path = "grupper/agent.rs"]
mod agent;
#[path = "grupper/anchor_thread.rs"]
mod anchor_thread;
#[path = "grupper/byramedlemmer.rs"]
mod byramedlemmer;
#[path = "grupper/client_invitation.rs"]
mod client_invitation;
#[path = "grupper/engagement.rs"]
mod engagement;
#[path = "grupper/firm_billing.rs"]
mod firm_billing;
#[path = "grupper/hosted_mcp.rs"]
mod hosted_mcp;
#[path = "grupper/integrasjon.rs"]
mod integrasjon;
#[path = "grupper/marketplace.rs"]
mod marketplace;
#[path = "grupper/matrix.rs"]
mod matrix;
#[path = "grupper/me_endpoint.rs"]
mod me_endpoint;
#[path = "grupper/meldinger.rs"]
mod meldinger;
#[path = "grupper/medlemmer.rs"]
mod members;
#[path = "grupper/offboarding.rs"]
mod offboarding;
#[path = "grupper/plattform.rs"]
mod plattform;
#[path = "grupper/subscription.rs"]
mod subscription;
#[path = "grupper/support_access.rs"]
mod support_access;
