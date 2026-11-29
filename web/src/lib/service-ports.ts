import type { Service } from "../api/services";

/**
 * host:port addresses the server publishes for this service outside http,
 * e.g. a database reachable from the internet on 203.0.113.4:5050
 */
export const publicPorts = (service: Service): string[] => {
	const host = service.public_ip || (typeof window === "undefined" ? "server" : window.location.hostname);
	const ports = service.port_mappings
		.filter((mapping) => mapping.public)
		.map((mapping) => `${host}:${mapping.host_port}${mapping.protocol === "udp" ? "/udp" : ""}`);
	if (service.external_port && service.external_port_public) ports.push(`${host}:${service.external_port}`);
	if (service.proxy_external_port && service.proxy_external_port_public)
		ports.push(`${host}:${service.proxy_external_port}`);
	return [...new Set(ports)];
};
