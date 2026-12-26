export const MAX_VIEW_NAME = 60;

export function viewParams(query: string): Record<string, string | string[]> {
  const params = new URLSearchParams(query);
  return Object.fromEntries(
    [...params].map(([key, value]) => {
      const values = params.getAll(key);
      return [key, values.length > 1 ? values : value];
    }),
  );
}

export function viewQuery(filter: Record<string, unknown>): string {
  const pairs = Object.entries(filter)
    .filter(([key]) => key !== "q")
    .flatMap(([key, value]) => [value].flat().map((v) => [key, String(v)]))
    .sort((a, b) => (a.join("=") < b.join("=") ? -1 : 1));
  return new URLSearchParams(pairs).toString();
}
