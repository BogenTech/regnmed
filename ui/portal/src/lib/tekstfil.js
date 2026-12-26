// The text of an exported CSV. Excel on Windows saves «CSV» as
// Windows-1252, and reading that as UTF-8 turns every æ, ø and å into a
// replacement character that then lands in names.
export async function readText(file) {
  const bytes = await file.arrayBuffer();
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return new TextDecoder("windows-1252").decode(bytes);
  }
}
