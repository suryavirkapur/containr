import type { Service } from "../api/services";

export type ResourceLimits = Service["resource_limits"];
export type ResourceLimitState = "explicit" | "fallback" | "none" | "legacy_none" | string;

const suffix = (state: ResourceLimitState) => {
	if (state === "fallback") return "server default";
	return undefined;
};

export const resourceLimitValue = (
	value: number | null | undefined,
	state: ResourceLimitState,
	unit: "memory" | "cpu" | "pids",
): string => {
	const qualifier = suffix(state);
	const unlimited =
		value == null || (unit === "pids" && value === -1) || state === "none" || state === "legacy_none";
	if (unlimited) {
		return state === "legacy_none" ? "No limit (legacy)" : "No limit";
	}
	const base =
		unit === "memory"
			? `${value} MB`
			: unit === "cpu"
				? `${value} ${value === 1 ? "core" : "cores"}`
				: String(value);
	return qualifier ? `${base} (${qualifier})` : base;
};

export const resourceLimitRows = (limits: ResourceLimits) => [
	{
		label: "Memory",
		value: resourceLimitValue(limits.effective_memory_limit_mb, limits.memory_state, "memory"),
	},
	{
		label: "CPU",
		value: resourceLimitValue(limits.effective_cpu_limit, limits.cpu_state, "cpu"),
	},
	{
		label: "Processes",
		value: resourceLimitValue(limits.effective_pids_limit, limits.pids_state, "pids"),
	},
];
