-- An approved system user that lacks a right regnmed added later gets it
-- through a change request, which the company approves in Altinn the same
-- way as the first request (docs/gov.md, «Godkjenning fra portalen»).
-- Altinn does not tell a vendor which rights a system user has, so
-- granted_rights is what regnmed has seen approved: the original request's
-- rights plus those of every accepted change request. Null when unknown,
-- as for an approval regnmed has no request for.
alter table altinn_system_user
    add column granted_rights     text[],
    add column change_request_id  text check (change_request_id <> ''),
    add column change_status      text check (change_status <> ''),
    add column change_confirm_url text;
