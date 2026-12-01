// /llms.txt (llmstxt.org), built from the docs collection so every page is listed as it is published.
import { getCollection } from "astro:content";

const SITE = "https://docs.regnmed.no";
const SECTIONS: [string, string][] = [
  ["brukerveiledning", "Brukerveiledning"],
  ["developers", "For utviklere"],
  ["en/developers", "For developers (English)"],
  ["teknisk", "Teknisk dokumentasjon"],
];

export async function GET() {
  const docs = await getCollection("docs");
  const line = (d: (typeof docs)[number]) => `- [${d.data.title}](${SITE}/${d.id}/)${d.data.description ? `: ${d.data.description}` : ""}`;
  const parent = (d: (typeof docs)[number]) => d.id.slice(0, d.id.lastIndexOf("/"));
  // Grouped by folder (api/* after the pages beside it), then in sidebar order.
  const order = (a: (typeof docs)[number], b: (typeof docs)[number]) =>
    parent(a).localeCompare(parent(b)) || (a.data.sidebar?.order ?? 999) - (b.data.sidebar?.order ?? 999) || a.data.title.localeCompare(b.data.title, "nb");
  const sections = SECTIONS.map(([dir, label]) => {
    const pages = docs.filter((d) => d.id.startsWith(`${dir}/`)).sort(order);
    return `## ${label}\n\n${pages.map(line).join("\n")}`;
  });
  const body = `# regnmed docs

> Brukerveiledning, utviklerdokumentasjon og teknisk dokumentasjon for regnmed, et norsk regnskapssystem med åpen kildekode (AGPL-3.0) der hovedboken kan etterprøves av alle parter.

regnmed er laget av BogenTech AS (https://www.bogentech.no). Produktsiden er https://www.regnmed.no (se også https://www.regnmed.no/llms.txt). Dokumentasjonen er på norsk; utviklerdelen finnes også på engelsk under /en/developers/. Teknisk dokumentasjon er revisjonsvendt: hva systemet garanterer, hvor det håndheves og hvor det testes.

${sections.join("\n\n")}

## Optional

- [Kildekode](https://github.com/BogenTech/regnmed): GitHub
`;
  return new Response(body, { headers: { "Content-Type": "text/markdown; charset=utf-8" } });
}
