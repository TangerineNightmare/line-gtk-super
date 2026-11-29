import { assertEquals } from "@std/assert";
import { locationPayload, parseLocation } from "../src/locations.ts";

Deno.test("locations accept numeric and decimal-string coordinates", () => {
  assertEquals(
    parseLocation({
      title: " Tokyo Tower ",
      address: "4 Chome-2-8 Shibakoen",
      latitude: "35.6586",
      longitude: 139.7454,
    }),
    {
      title: "Tokyo Tower",
      address: "4 Chome-2-8 Shibakoen",
      latitude: 35.6586,
      longitude: 139.7454,
    },
  );
  assertEquals(parseLocation({ latitude: "-0.5", longitude: "-120" }), {
    title: "",
    address: "",
    latitude: -0.5,
    longitude: -120,
  });
});

Deno.test("locations reject missing, malformed and out-of-range points", () => {
  for (
    const value of [
      null,
      "35,139",
      { latitude: 35 },
      { latitude: "35e1", longitude: 1 },
      { latitude: "abc", longitude: 1 },
      { latitude: 91, longitude: 0 },
      { latitude: 0, longitude: 181 },
      { latitude: Number.NaN, longitude: 0 },
    ]
  ) assertEquals(parseLocation(value), null);
});

Deno.test("only location messages carry a location field", () => {
  assertEquals(
    locationPayload({ location: { latitude: 1, longitude: 2 } }, "NONE"),
    {},
  );
  assertEquals(locationPayload({}, "LOCATION"), { location: null });
});
