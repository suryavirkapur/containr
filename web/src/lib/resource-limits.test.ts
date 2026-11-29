import { describe, expect, it } from "vitest";
import { resourceLimitValue } from "./resource-limits";

describe("resourceLimitValue", () => {
	it("marks legacy unlimited services clearly", () => {
		expect(resourceLimitValue(null, "legacy_none", "memory")).toBe("No limit (legacy)");
	});

	it("labels fallback values as server defaults", () => {
		expect(resourceLimitValue(2048, "fallback", "memory")).toBe("2048 MB (server default)");
	});

	it("shows explicit values without qualification", () => {
		expect(resourceLimitValue(0.5, "explicit", "cpu")).toBe("0.5 cores");
		expect(resourceLimitValue(512, "explicit", "pids")).toBe("512");
	});

	it("treats docker pids -1 as unlimited", () => {
		expect(resourceLimitValue(-1, "explicit", "pids")).toBe("No limit");
	});
});
