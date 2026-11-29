export type LocationInfo = {
  title: string;
  address: string;
  latitude: number;
  longitude: number;
};

/** LINE sends coordinates as numbers or, in E2EE payloads, decimal strings. */
function coordinate(value: unknown): number | null {
  if (typeof value === "number") return value;
  if (typeof value !== "string") return null;
  const decimal = value.trim();
  if (!/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)$/.test(decimal)) return null;
  return Number(decimal);
}

export function parseLocation(value: unknown): LocationInfo | null {
  if (!value || typeof value !== "object") return null;
  if (!("latitude" in value) || !("longitude" in value)) return null;
  const latitude = coordinate(value.latitude);
  const longitude = coordinate(value.longitude);
  if (
    latitude === null || longitude === null ||
    !Number.isFinite(latitude) || !Number.isFinite(longitude) ||
    Math.abs(latitude) > 90 || Math.abs(longitude) > 180
  ) return null;
  return {
    title: "title" in value && typeof value.title === "string"
      ? value.title.trim()
      : "",
    address: "address" in value && typeof value.address === "string"
      ? value.address.trim()
      : "",
    latitude,
    longitude,
  };
}

export function locationPayload(
  raw: { location?: unknown },
  contentType: string,
): { location?: LocationInfo | null } {
  return contentType === "LOCATION"
    ? { location: parseLocation(raw.location) }
    : {};
}
