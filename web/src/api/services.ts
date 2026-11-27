import { api, type components } from "./index";
import type { paths } from "./schema";

export type Service = components["schemas"]["InventoryServiceResponse"];
export type ServiceDeployment = components["schemas"]["DeploymentResponse"];
export type ServiceSettings = components["schemas"]["ServiceSettingsResponse"];
export type HttpRequestLog = components["schemas"]["HttpRequestLogResponse"];
export type ServiceCertificate = components["schemas"]["CertificateResponse"];
export type ServiceCertificateReissue = components["schemas"]["ReissueResponse"];
export type RotateDeployWebhook = components["schemas"]["RotateDeployWebhookResponse"];
export type ServiceAction = "start" | "stop" | "restart";

export type CreateServiceBody =
	paths["/api/services"]["post"]["requestBody"]["content"]["application/json"];
export type UpdateServiceBody =
	paths["/api/services/{id}"]["patch"]["requestBody"]["content"]["application/json"];
export type DeploymentTriggerBody =
	paths["/api/services/{id}/deployments"]["post"]["requestBody"]["content"]["application/json"];
type DeploymentRollbackBody =
	paths["/api/services/{id}/deployments/{deployment_id}/rollback"]["post"]["requestBody"]["content"]["application/json"];
type CertificateReissueBody =
	paths["/api/services/{id}/certificate/reissue"]["post"]["requestBody"]["content"]["application/json"];

export const createService = async (body: CreateServiceBody): Promise<Service> => {
	const { data, error } = await api.POST("/api/services", { body });
	if (error) throw error;
	if (!data) throw new Error("missing service response");
	return data;
};

export const listServices = async (groupId?: string): Promise<Service[]> => {
	const { data, error } = groupId
		? await api.GET("/api/services", { params: { query: { group_id: groupId } } })
		: await api.GET("/api/services");
	if (error) throw error;
	return data ?? [];
};

export const getService = async (id: string): Promise<Service> => {
	const { data, error } = await api.GET("/api/services/{id}", { params: { path: { id } } });
	if (error) throw error;
	if (!data) throw new Error("missing service response");
	return data;
};

export const getServiceSettings = async (id: string): Promise<ServiceSettings | null> => {
	const { data, error, response } = await api.GET("/api/services/{id}/settings", {
		params: { path: { id } },
	});
	if (error || !response.ok) {
		if (response.status === 400) return null;
		throw error ?? new Error(`settings request failed: ${response.status}`);
	}
	if (!data) throw new Error("missing service settings response");
	return data;
};

export const updateService = async (id: string, body: UpdateServiceBody): Promise<Service> => {
	const { data, error } = await api.PATCH("/api/services/{id}", { params: { path: { id } }, body });
	if (error) throw error;
	if (!data) throw new Error("missing service response");
	return data;
};

export const getServiceLogs = async (id: string, tail = 200): Promise<string | null> => {
	const { data, error, response } = await api.GET("/api/services/{id}/logs", {
		params: {
			path: { id },
			query: { tail },
		},
	});
	if (error || !response.ok) return null;
	return data?.logs ?? "";
};

export const getServiceHttpLogs = async (
	id: string,
	limit = 100,
	offset = 0,
): Promise<HttpRequestLog[]> => {
	const { data, error } = await api.GET("/api/services/{id}/http-logs", {
		params: {
			path: { id },
			query: { limit, offset },
		},
	});
	if (error) throw error;
	return data ?? [];
};

export const getServiceCertificates = async (id: string): Promise<ServiceCertificate[]> => {
	const { data, error } = await api.GET("/api/services/{id}/certificate", {
		params: { path: { id } },
	});
	if (error) throw error;
	return data ?? [];
};

export const reissueServiceCertificate = async (
	id: string,
	body?: CertificateReissueBody,
): Promise<ServiceCertificateReissue> => {
	const { data, error } = await api.POST("/api/services/{id}/certificate/reissue", {
		params: { path: { id } },
		body: body ?? {},
	});
	if (error) throw error;
	if (!data) throw new Error("missing certificate reissue response");
	return data;
};

export const runServiceAction = async (id: string, action: ServiceAction): Promise<Service> => {
	const { data, error } = await api.POST("/api/services/{id}/actions/{action}", {
		params: {
			path: {
				id,
				action,
			},
		},
	});
	if (error) throw error;
	if (!data) throw new Error("missing service response");
	return data;
};

export const deleteService = async (id: string): Promise<void> => {
	const { error } = await api.DELETE("/api/services/{id}", { params: { path: { id } } });
	if (error) throw error;
};

export const listServiceDeployments = async (id: string): Promise<ServiceDeployment[]> => {
	const { data, error, response } = await api.GET("/api/services/{id}/deployments", {
		params: { path: { id } },
	});
	// 400 means the service has no deployments (e.g. a managed database)
	if (response.status === 400) return [];
	if (error) throw error;
	return data ?? [];
};

export const getServiceDeployment = async (
	id: string,
	deploymentId: string,
): Promise<ServiceDeployment> => {
	const { data, error } = await api.GET("/api/services/{id}/deployments/{deployment_id}", {
		params: {
			path: {
				id,
				deployment_id: deploymentId,
			},
		},
	});
	if (error) throw error;
	if (!data) throw new Error("missing deployment response");
	return data;
};

export const triggerServiceDeployment = async (
	id: string,
	body?: DeploymentTriggerBody,
): Promise<ServiceDeployment> => {
	const { data, error } = await api.POST("/api/services/{id}/deployments", {
		params: { path: { id } },
		body: body ?? {},
	});
	if (error) throw error;
	if (!data) throw new Error("missing deployment response");
	return data;
};


export const rotateServiceDeployWebhook = async (id: string): Promise<RotateDeployWebhook> => {
	const { data, error } = await api.POST("/api/services/{id}/deploy-webhook-token/rotate", {
		params: { path: { id } },
	});
	if (error) throw error;
	if (!data) throw new Error("missing webhook rotation response");
	return data;
};

export const rollbackServiceDeployment = async (
	id: string,
	deploymentId: string,
	body?: DeploymentRollbackBody,
): Promise<ServiceDeployment> => {
	const { data, error } = await api.POST(
		"/api/services/{id}/deployments/{deployment_id}/rollback",
		{
			params: {
				path: {
					id,
					deployment_id: deploymentId,
				},
			},
			body: body ?? {},
		},
	);
	if (error) throw error;
	if (!data) throw new Error("missing deployment response");
	return data;
};

export const getServiceDeploymentLogs = async (
	id: string,
	deploymentId: string,
	limit = 200,
	offset = 0,
): Promise<string[]> => {
	const { data, error } = await api.GET("/api/services/{id}/deployments/{deployment_id}/logs", {
		params: {
			path: {
				id,
				deployment_id: deploymentId,
			},
			query: {
				limit,
				offset,
			},
		},
	});
	if (error) throw error;
	return data ?? [];
};
