// @vitest-environment node
import { describe, expect, it } from "vitest";
import type { Service } from "../api/services";
import { publicPorts } from "./service-ports";

const service = (overrides: Partial<Service>): Service =>
	({
		public_ip: "203.0.113.10",
		port_mappings: [],
		external_port: null,
		external_port_public: false,
		proxy_external_port: null,
		proxy_external_port_public: false,
		...overrides,
	}) as Service;

describe("publicPorts", () => {
	it("only reports explicitly public direct ports", () => {
		expect(
			publicPorts(
				service({
					port_mappings: [
						{ host_port: 18080, container_port: 80, protocol: "tcp", public: false },
						{ host_port: 18081, container_port: 80, protocol: "tcp", public: true },
					],
					external_port: 15432,
					external_port_public: false,
					proxy_external_port: 16432,
					proxy_external_port_public: true,
				}),
			),
		).toEqual(["203.0.113.10:18081", "203.0.113.10:16432"]);
	});
});
