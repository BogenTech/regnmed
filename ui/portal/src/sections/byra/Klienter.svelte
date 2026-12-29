<script>
  // The firm's clients. An active client links straight to its books —
  // the reason an accountant opens this page. Ended engagements are
  // history: listed apart, without a link (the access ended with them).
  //
  // Each client also has the byrå's CONTACT: who the client's people can
  // write to in Meldinger (docs/meldinger.md). Until an admin chooses,
  // it is the byrå's admins.
  import { formatDate, today, krWhole } from "../../lib/format.js";
  import { api, send } from "../../lib/api.js";
  import { toast } from "../../lib/toast.svelte.js";
  import Card from "../../components/Card.svelte";
  import { omfangNavn, delKlienter, arbeid, etterArbeid, naarKlient } from "./byra.js";

  let { firmId, clients, contacts = {}, admin = false, medlemmer = [], onDone } = $props();

  let delt = $derived(delKlienter(clients, today()));

  // The work queue (#419 F17): what waits in each client, fetched apart so
  // the list shows at once and the figures arrive after.
  let arbeidPer = $state(null);
  let sortering = $state("arbeid");
  $effect(() => {
    const id = firmId;
    void clients; // a client accepted or ended since: fetch the figures again
    api("/firms/" + id + "/clients/work")
      .then((r) => id === firmId && (arbeidPer = Object.fromEntries(r.clients.map((c) => [c.company_id, c]))))
      .catch(() => id === firmId && (arbeidPer = {}));
  });
  let aktiveListe = $derived(
    sortering === "arbeid" && arbeidPer ? etterArbeid(delt.aktive, arbeidPer) : delt.aktive,
  );
  // Who can be the contact: an active member who works with the client. A
  // chosen one who no longer does counts as not chosen, as on the server.
  const kandidater = (e) => medlemmer.filter((m) => m.aktiv && naarKlient(m, e.company_id));

  function kontakt(e) {
    const valgt = contacts[e.engagement_id] || [];
    if (valgt.length && !admin) return valgt.length + " valgt";
    const navn = kandidater(e).filter((m) => valgt.includes(m.person_id)).map((m) => m.navn);
    return navn.length ? navn.join(", ") : "byråets administratorer";
  }

  async function velg(e, personId, på) {
    const mulige = kandidater(e).map((m) => m.person_id);
    const valgt = new Set((contacts[e.engagement_id] || []).filter((id) => mulige.includes(id)));
    if (på) valgt.add(personId);
    else valgt.delete(personId);
    try {
      await send("PUT", "/firms/" + firmId + "/engagements/" + e.engagement_id + "/contacts", {
        person_ids: [...valgt],
      });
      onDone?.();
    } catch (error) {
      toast(error.message, false);
    }
  }
</script>

<Card title="Klienter">
  {#if delt.aktive.length > 1}
    <div class="flex items-center gap-2 mb-2 text-sm">
      <span class="opacity-70" id="klient-sortering">Sorter etter</span>
      <div class="join" role="group" aria-labelledby="klient-sortering">
        <button
          class="btn btn-xs join-item {sortering === 'arbeid' ? 'btn-active' : ''}"
          aria-pressed={sortering === "arbeid"}
          onclick={() => (sortering = "arbeid")}>Hva som haster</button
        >
        <button
          class="btn btn-xs join-item {sortering === 'navn' ? 'btn-active' : ''}"
          aria-pressed={sortering === "navn"}
          onclick={() => (sortering = "navn")}>Navn</button
        >
      </div>
    </div>
  {/if}
  {#if delt.aktive.length}
    <ul class="divide-y divide-base-200" aria-label="Aktive klienter">
      {#each aktiveListe as e (e.engagement_id)}
        <li>
          {#if e.valid_from > today()}
            <!-- Not started: the access does not exist yet, so no link. -->
            <div class="flex flex-wrap items-baseline gap-x-3 py-2 px-1">
              <span class="font-medium">{e.company}</span>
              <span class="text-xs opacity-70">
                {omfangNavn(e.role)} fra {formatDate(e.valid_from)}
              </span>
            </div>
          {:else}
            <a
              class="flex flex-wrap items-baseline gap-x-3 py-2 px-1 rounded hover:bg-base-200 focus-visible:bg-base-200"
              href={"#/c/" + e.company_id + "/oversikt"}
            >
              <span class="font-medium link link-hover">{e.company}</span>
              <span class="text-xs opacity-70">
                {omfangNavn(e.role)} siden {formatDate(e.valid_from)}{e.valid_to
                  ? ", avsluttes " + formatDate(e.valid_to)
                  : ""}
              </span>
            </a>
            {@const w = arbeidPer?.[e.company_id]}
            {@const linjer = arbeid(w, today(), krWhole)}
            <div class="px-1 pb-1 text-sm">
              {#if arbeidPer === null}
                <span class="text-xs opacity-60">Henter status …</span>
              {:else if linjer.length}
                <ul class="flex flex-wrap gap-x-4 gap-y-1" aria-label={"Venter hos " + e.company}>
                  {#each linjer as l (l.tekst)}
                    <li class="flex items-center gap-1.5">
                      {#if l.haster}<span class="status status-warning" aria-hidden="true"></span>{/if}
                      <a class="link link-hover {l.haster ? 'font-semibold' : ''}" href={"#/c/" + e.company_id + "/" + l.til}>
                        {l.tekst}</a
                      >{#if l.detalj}<span class="opacity-70">, {l.detalj}</span>{/if}
                    </li>
                  {/each}
                </ul>
              {:else if w?.access}
                <span class="text-xs opacity-70">Ingenting venter</span>
              {/if}
            </div>
            <div class="flex flex-wrap items-center gap-x-2 px-1 pb-2 text-xs opacity-80">
              <span>Kontakt for kunden: {kontakt(e)}</span>
              {#if admin}
                <!-- Inline, not a floating dropdown: the card clips
                     overflow, and on a phone inline is what fits. -->
                <details class="w-full sm:w-auto">
                  <summary class="link">endre</summary>
                  <ul class="menu menu-sm bg-base-200 rounded-box w-60 mt-1">
                    {#each kandidater(e) as m (m.person_id)}
                      <li>
                        <label class="flex gap-2">
                          <input
                            type="checkbox"
                            class="checkbox checkbox-xs"
                            checked={(contacts[e.engagement_id] || []).includes(m.person_id)}
                            onchange={(ev) => velg(e, m.person_id, ev.currentTarget.checked)}
                          />
                          {m.navn}
                        </label>
                      </li>
                    {/each}
                  </ul>
                </details>
              {/if}
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="text-sm opacity-70">
      Ingen aktive klienter ennå. Når byrået godtar en forespørsel, eller en kunde godtar invitasjonen deres, kommer selskapet hit.
    </p>
  {/if}
  {#if delt.avsluttede.length}
    <details class="mt-3">
      <summary class="text-sm cursor-pointer opacity-70">
        Avsluttede oppdrag ({delt.avsluttede.length})
      </summary>
      <ul class="text-sm mt-1" aria-label="Avsluttede oppdrag">
        {#each delt.avsluttede as e (e.engagement_id)}
          <li class="py-1">
            {e.company}
            <span class="text-xs opacity-70">
              {omfangNavn(e.role)}, {formatDate(e.valid_from)} til {formatDate(e.valid_to)}
            </span>
          </li>
        {/each}
      </ul>
    </details>
  {/if}
</Card>
