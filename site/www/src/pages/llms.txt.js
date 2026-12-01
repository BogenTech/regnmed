// /llms.txt (llmstxt.org): built from the pages' own <Base title description>, so a new page
// shows up here without anyone remembering this file.
import { DOCS, REPO, APP } from "../data/links.js";

const sources = import.meta.glob("./*.astro", { query: "?raw", import: "default", eager: true });
const attr = (src, name) => src.match(new RegExp(`<Base[^>]*?\\s${name}="([^"]*)"`, "s"))?.[1];

export function GET() {
  const pages = Object.entries(sources)
    .map(([file, src]) => ({ slug: file.slice(2, -6), title: attr(src, "title"), description: attr(src, "description") }))
    .filter((p) => !["index", "404"].includes(p.slug))
    .map((p) => { if (!p.title || !p.description) throw new Error(`llms.txt: no literal title/description on <Base> in ${p.slug}.astro`); return p; })
    .sort((a, b) => a.slug.localeCompare(b.slug));
  const home = attr(sources["./index.astro"], "description");
  const body = `# regnmed

> ${home}

regnmed er et skybasert regnskapssystem for norske bedrifter, regnskapsførere og revisorer, med åpen kildekode (AGPL-3.0). Hovedboken er hash-kjedet og forankret eksternt, så hver part kan etterprøve den selv. Laget av BogenTech AS (https://www.bogentech.no). Nettstedet er på norsk; utviklerdokumentasjonen finnes også på engelsk.

## Sider

${pages.map((p) => `- [${p.title}](https://www.regnmed.no/${p.slug}/): ${p.description}`).join("\n")}

## Dokumentasjon

- [Brukerveiledning](${DOCS}/): Slik bruker du regnmed
- [For utviklere](${DOCS}/developers/): API, integrasjoner og MCP-server for AI-agenter
- [For developers (English)](${DOCS}/en/developers/): API and integration docs in English
- [Teknisk dokumentasjon](${DOCS}/teknisk/): Hva systemet garanterer og hvor det håndheves, skrevet for revisorer

## Valgfritt

- [Kildekode](${REPO}): GitHub
- [Logg inn](${APP}): Selve applikasjonen
`;
  return new Response(body, { headers: { "Content-Type": "text/markdown; charset=utf-8" } });
}
