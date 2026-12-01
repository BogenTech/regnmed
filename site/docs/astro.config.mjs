import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";

export default defineConfig({
  site: "https://docs.regnmed.no",
  integrations: [
    starlight({
      title: "regnmed docs",
      description:
        "Brukerveiledning, utviklerdokumentasjon og teknisk dokumentasjon for regnmed, regnskapssystemet du kan etterprøve.",
      defaultLocale: "root",
      locales: { root: { label: "Norsk", lang: "nb" }, en: { label: "English", lang: "en" } },
      logo: { src: "./src/assets/logo.svg", alt: "regnmed" },
      favicon: "/favicon.svg",
      social: [{ icon: "github", label: "GitHub", href: "https://github.com/BogenTech/regnmed" }],
      editLink: { baseUrl: "https://github.com/BogenTech/regnmed/edit/main/site/docs/" },
      routeMiddleware: "./src/routeData.ts",
      customCss: ["./src/styles/docs.css"],
      head: [
        // Share card and publisher are the product site's, so both sites read as one product.
        { tag: "meta", attrs: { property: "og:image", content: "https://www.regnmed.no/og.png" } },
        { tag: "meta", attrs: { property: "og:image:width", content: "1200" } },
        { tag: "meta", attrs: { property: "og:image:height", content: "630" } },
        { tag: "meta", attrs: { property: "og:image:alt", content: "regnmed – regnskap du kan etterprøve" } },
        {
          tag: "script",
          attrs: { type: "application/ld+json" },
          content: JSON.stringify({
            "@context": "https://schema.org",
            "@graph": [
              { "@type": "Organization", "@id": "https://www.bogentech.no/#org", name: "BogenTech AS", url: "https://www.bogentech.no", taxID: "935115086", identifier: { "@type": "PropertyValue", propertyID: "orgnr", value: "935115086" } },
              { "@type": "WebSite", "@id": "https://docs.regnmed.no/#site", name: "regnmed docs", url: "https://docs.regnmed.no/", inLanguage: ["nb", "en"], publisher: { "@id": "https://www.bogentech.no/#org" }, about: { "@type": "SoftwareApplication", "@id": "https://www.regnmed.no/#app", name: "regnmed", url: "https://www.regnmed.no/" } },
            ],
          }),
        },
      ],
      lastUpdated: false,
      sidebar: [
        { label: "Brukerveiledning", translations: { en: "User guide (Norwegian)" }, items: [{ autogenerate: { directory: "brukerveiledning" } }] },
        { label: "For utviklere", translations: { en: "For developers" }, items: [{ autogenerate: { directory: "developers" } }] },
        { label: "Teknisk dokumentasjon", translations: { en: "Technical documentation (Norwegian)" }, collapsed: true, items: [{ autogenerate: { directory: "teknisk" } }] },
      ],
    }),
  ],
});
