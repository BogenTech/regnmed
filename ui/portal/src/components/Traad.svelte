<script>
  // Spørsmål og svar ved siden av bilaget (#96, docs/meldinger.md §10):
  // «hva er dette?» stilles her, ikke på e-post utenfor sporet. Den som
  // kan se ankeret, kan lese og skrive. Meldinger rettes aldri — en
  // rettelse er en ny melding.
  import { api, post } from "../lib/api.js";
  import { refreshUnread } from "../lib/chat.svelte.js";
  import { formatTime } from "../lib/format.js";
  import { toast } from "../lib/toast.svelte.js";

  let { companyId, kind, anchorId } = $props();

  const path = $derived("/companies/" + companyId + "/threads/" + kind + "/" + anchorId);
  let meldinger = $state(null);
  let feil = $state("");
  let tekst = $state("");
  let sender = $state(false);

  async function load() {
    try {
      meldinger = (await api(path))?.meldinger ?? [];
      feil = "";
    } catch (e) {
      meldinger = [];
      feil = e.message;
      return;
    }
    // Å se tråden er å ha lest den: merket og bjella følger.
    const siste = meldinger.at(-1);
    if (siste && !siste.egen) {
      post(path + "/read", { until: siste.tidspunkt })
        .then(refreshUnread)
        .catch(() => {});
    }
  }

  $effect(() => {
    path;
    load();
  });

  async function send(e) {
    e.preventDefault();
    if (!tekst.trim() || sender) return;
    sender = true;
    try {
      await post(path, { tekst });
      tekst = "";
      await load();
    } catch (err) {
      toast(err.message, false);
    } finally {
      sender = false;
    }
  }
</script>

<section class="card card-border border-base-200 bg-base-100 mt-6" aria-labelledby={"traad-" + anchorId}>
  <div class="card-body gap-3">
    <h2 id={"traad-" + anchorId} class="card-title text-base">Spørsmål og svar</h2>
    {#if feil}
      <div class="alert alert-warning text-sm"><span>{feil}</span></div>
    {:else if meldinger === null}
      <span class="loading loading-dots loading-sm" aria-label="Henter meldinger"></span>
    {:else if meldinger.length === 0}
      <p class="text-sm opacity-70">
        Lurer du på noe her? Spør, så står spørsmålet og svaret ved siden av — for alle som ser dette.
      </p>
    {:else}
      <ul class="flex flex-col gap-1">
        {#each meldinger as m (m.id)}
          <li class="chat {m.egen ? 'chat-end' : 'chat-start'}">
            <div class="chat-header text-xs">
              {m.fra} <time class="opacity-60" datetime={m.tidspunkt}>{formatTime(m.tidspunkt)}</time>
            </div>
            <div class="chat-bubble whitespace-pre-wrap break-words {m.egen ? 'chat-bubble-primary' : ''}">{m.tekst}</div>
          </li>
        {/each}
      </ul>
    {/if}
    {#if !feil}
      <form class="flex flex-col gap-2" onsubmit={send}>
        <label class="sr-only" for={"traad-tekst-" + anchorId}>Ny melding</label>
        <textarea
          id={"traad-tekst-" + anchorId}
          class="textarea w-full"
          rows="2"
          maxlength="8000"
          placeholder="Skriv et spørsmål eller svar …"
          aria-keyshortcuts="Control+Enter Meta+Enter"
          bind:value={tekst}
          onkeydown={(e) => e.key === "Enter" && (e.ctrlKey || e.metaKey) && send(e)}
        ></textarea>
        <div class="flex items-center justify-end gap-3">
          <span class="text-xs opacity-60 hidden sm:inline">Ctrl+Enter sender</span>
          <button class="btn btn-primary btn-sm" disabled={sender || !tekst.trim()}>Send</button>
        </div>
      </form>
    {/if}
  </div>
</section>
