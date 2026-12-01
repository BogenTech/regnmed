import { defineRouteMiddleware } from "@astrojs/starlight/route-data";

// /en/brukerveiledning/* and /en/teknisk/* are Norwegian fallbacks. Keep them out of
// search engines and out of the (English) search index; they exist so the sidebar links resolve.
export const onRequest = defineRouteMiddleware((context) => {
  const route = context.locals.starlightRoute;
  if (route.id === "404") route.head.push({ tag: "meta", attrs: { name: "robots", content: "noindex" } });
  // Only developers/ is translated; elsewhere the "en" alternate is a noindexed Norwegian copy, not a translation.
  if (/^(en\/)?(brukerveiledning|teknisk)(\/|$)/.test(route.id)) route.head = route.head.filter((h) => !h.attrs?.hreflang);
  if (!route.isFallback) return;
  route.entry.data.pagefind = false;
  route.head.push({ tag: "meta", attrs: { name: "robots", content: "noindex" } });
});
