import { expect, test } from "bun:test";
import { newestVersion, pointerVersion, publicationPlan } from "./publish-release";

test("an older release can advance a lagging platform without becoming latest", () => {
  expect(publicationPlan("0.19.0", "v0.20.0", "0.18.0")).toEqual({
    newLatest: false, advance: true,
  });
  expect(publicationPlan("0.19.0", "v0.20.0", "0.20.0")).toEqual({
    newLatest: false, advance: false,
  });
});

test("a fresh stable platform can become latest while a prerelease cannot", () => {
  expect(publicationPlan("0.21.0", "v0.20.0", undefined)).toEqual({
    newLatest: true, advance: true,
  });
  expect(publicationPlan("0.21.0-beta.1", "v0.20.0", "0.20.0")).toEqual({
    newLatest: false, advance: false,
  });
});

test("a feed ahead of the installer pointer prevents a downgrade after partial publication", () => {
  const live = newestVersion(["0.19.0", "0.21.0", "0.18.0"]);
  expect(publicationPlan("0.20.0", "v0.22.0", live).advance).toBe(false);
  expect(publicationPlan("0.21.0", "v0.22.0", live).advance).toBe(true);
});

test("the live platform version comes from the package pointer", () => {
  expect(pointerVersion("linux", "0.19.0\n")).toBe("0.19.0");
  expect(pointerVersion("macos", `<enclosure url="https://github.com/goddard-ai/goddard/releases/download/v0.18.0/Goddard-0.18.0.zip"/>`)).toBe("0.18.0");
  expect(() => pointerVersion("macos", "<rss/>")).toThrow("Invalid macos release pointer");
});
