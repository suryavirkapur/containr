//! rustfs storage manager
//!
//! manages storage buckets via s3-compatible api for rustfs

use std::path::Path;

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

use aws_sdk_s3::{
    config::{Credentials, Region},
    primitives::ByteStream,
    Client, Config,
};
use aws_smithy_http_client::tls::{rustls_provider::CryptoMode, Provider};
use tracing::{error, info};

use crate::error::{ClientError, Result};
use containr_common::managed_services::StorageBucket;

/// manages rustfs storage operations
pub struct StorageManager {
    client: Client,
    _endpoint: String,
}

type HmacSha256 = Hmac<Sha256>;

/// minimal sigv4-signed client for rustfs's native admin api.
///
/// rustfs admin endpoints live outside the s3 api and are not modeled by
/// the aws sdk. only the iam operations needed for scoped bucket users are
/// implemented here; errors intentionally omit response bodies so a flawed
/// endpoint cannot echo credential material into containr's logs.
pub struct RustfsAdminClient {
    client: reqwest::Client,
    endpoint: String,
    access_key: String,
    secret_key: String,
}

impl RustfsAdminClient {
    /// creates an admin client for the rustfs management endpoint
    pub fn new(
        endpoint: &str,
        access_key: &str,
        secret_key: &str,
    ) -> Result<Self> {
        let url = reqwest::Url::parse(endpoint).map_err(|e| {
            ClientError::Operation(format!(
                "invalid rustfs management endpoint: {}",
                e
            ))
        })?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none()
        {
            return Err(ClientError::Operation(
                "rustfs management endpoint must be an http(s) url".to_string(),
            ));
        }

        Ok(Self {
            client: reqwest::Client::new(),
            endpoint: endpoint.trim_end_matches('/').to_string(),
            access_key: access_key.to_string(),
            secret_key: secret_key.to_string(),
        })
    }

    /// creates or repairs the user and bucket-scoped policy for a bucket.
    /// the user is limited to object operations on exactly that bucket.
    pub async fn ensure_scoped_bucket_credentials(
        &self,
        bucket_name: &str,
        access_key: &str,
        secret_key: &str,
    ) -> Result<()> {
        let policy_name = scoped_bucket_policy_name(bucket_name);
        let policy = scoped_bucket_policy(bucket_name);
        self.admin_request(
            reqwest::Method::PUT,
            "/rustfs/admin/v3/add-canned-policy",
            &[("name", &policy_name)],
            Some(policy.as_bytes()),
            "application/json",
        )
        .await?;

        let user = serde_json::json!({
            "secretKey": secret_key,
            "status": "enabled",
        })
        .to_string();
        self.admin_request(
            reqwest::Method::PUT,
            "/rustfs/admin/v3/add-user",
            &[("accessKey", access_key)],
            Some(user.as_bytes()),
            "application/json",
        )
        .await?;

        self.admin_request(
            reqwest::Method::PUT,
            "/rustfs/admin/v3/set-user-or-group-policy",
            &[
                ("policyName", &policy_name),
                ("userOrGroup", access_key),
                ("isGroup", "false"),
            ],
            None,
            "application/json",
        )
        .await
    }

    /// best-effort removal of the scoped user and its policy
    pub async fn remove_scoped_bucket_credentials(
        &self,
        bucket_name: &str,
        access_key: &str,
    ) -> Result<()> {
        self.admin_request(
            reqwest::Method::DELETE,
            "/rustfs/admin/v3/remove-user",
            &[("accessKey", access_key)],
            None,
            "application/json",
        )
        .await?;

        let policy_name = scoped_bucket_policy_name(bucket_name);
        self.admin_request(
            reqwest::Method::DELETE,
            "/rustfs/admin/v3/remove-canned-policy",
            &[("name", &policy_name)],
            None,
            "application/json",
        )
        .await
    }

    async fn admin_request(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&[u8]>,
        content_type: &str,
    ) -> Result<()> {
        let body = body.unwrap_or(&[]);
        let payload_hash = hex::encode(Sha256::digest(body));
        let now = chrono::Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date = now.format("%Y%m%d").to_string();

        let url = reqwest::Url::parse(&format!("{}{}", self.endpoint, path))
            .map_err(|e| {
                ClientError::Operation(format!(
                    "invalid rustfs admin endpoint: {}",
                    e
                ))
            })?;
        let host = host_header(&url).ok_or_else(|| {
            ClientError::Operation(
                "rustfs admin endpoint has no host".to_string(),
            )
        })?;

        let authorization = sign_v4(SignInput {
            method: method.as_str(),
            path: url.path(),
            query,
            host: &host,
            payload_hash: &payload_hash,
            amz_date: &amz_date,
            date: &date,
            access_key: &self.access_key,
            secret_key: &self.secret_key,
        });

        let response = self
            .client
            .request(method, url)
            .header("host", host)
            .header("x-amz-date", amz_date)
            .header("x-amz-content-sha256", payload_hash)
            .header("authorization", authorization)
            .header("content-type", content_type)
            .body(body.to_vec())
            .send()
            .await
            .map_err(|e| {
                ClientError::Operation(format!(
                    "rustfs admin request failed: {}",
                    e
                ))
            })?;

        if response.status().is_success() {
            return Ok(());
        }

        Err(ClientError::Operation(format!(
            "rustfs admin request failed with status {}",
            response.status()
        )))
    }
}

struct SignInput<'a> {
    method: &'a str,
    path: &'a str,
    query: &'a [(&'a str, &'a str)],
    host: &'a str,
    payload_hash: &'a str,
    amz_date: &'a str,
    date: &'a str,
    access_key: &'a str,
    secret_key: &'a str,
}

fn sign_v4(input: SignInput<'_>) -> String {
    let mut query = input
        .query
        .iter()
        .map(|(key, value)| {
            format!("{}={}", aws_uri_encode(key), aws_uri_encode(value))
        })
        .collect::<Vec<_>>();
    query.sort();

    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        input.method,
        aws_uri_encode_path(input.path),
        query.join("&"),
        format!(
            "host:{}\nx-amz-content-sha256:{}\nx-amz-date:{}\n",
            input.host, input.payload_hash, input.amz_date
        )
        .as_str(),
        "host;x-amz-content-sha256;x-amz-date",
        input.payload_hash
    );
    let scope = format!("{}/us-east-1/s3/aws4_request", input.date);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{}\n{}",
        input.amz_date,
        scope,
        hex::encode(Sha256::digest(canonical_request.as_bytes()))
    );

    let date_key = hmac_sha256(
        format!("AWS4{}", input.secret_key).as_bytes(),
        input.date.as_bytes(),
    );
    let region_key = hmac_sha256(&date_key, b"us-east-1");
    let service_key = hmac_sha256(&region_key, b"s3");
    let signing_key = hmac_sha256(&service_key, b"aws4_request");
    let signature =
        hex::encode(hmac_sha256(&signing_key, string_to_sign.as_bytes()));

    format!(
        "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature={}",
        input.access_key, scope, signature
    )
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key)
        .expect("hmac accepts keys of any length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn aws_uri_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~')
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

fn aws_uri_encode_path(path: &str) -> String {
    path.split('/')
        .map(aws_uri_encode)
        .collect::<Vec<_>>()
        .join("/")
}

fn host_header(url: &reqwest::Url) -> Option<String> {
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{}:{}", host, port),
        None => host.to_string(),
    })
}

/// deterministic iam policy name for one bucket
pub fn scoped_bucket_policy_name(bucket_name: &str) -> String {
    format!("containr-bucket-{}", bucket_name)
}

/// read/write object access restricted to exactly one bucket
pub fn scoped_bucket_policy(bucket_name: &str) -> String {
    serde_json::json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Allow",
                "Action": [
                    "s3:GetBucketLocation",
                    "s3:ListBucket",
                    "s3:ListBucketMultipartUploads"
                ],
                "Resource": [format!("arn:aws:s3:::{}", bucket_name)]
            },
            {
                "Effect": "Allow",
                "Action": [
                    "s3:AbortMultipartUpload",
                    "s3:DeleteObject",
                    "s3:GetObject",
                    "s3:ListMultipartUploadParts",
                    "s3:PutObject"
                ],
                "Resource": [format!("arn:aws:s3:::{}/*", bucket_name)]
            }
        ]
    })
    .to_string()
}

impl StorageManager {
    /// creates a new storage manager connected to rustfs
    pub async fn new(
        endpoint: &str,
        access_key: &str,
        secret_key: &str,
    ) -> Result<Self> {
        let creds =
            Credentials::new(access_key, secret_key, None, None, "containr");

        // aws-smithy builds its own ring-only provider here; its custom
        // provider variant requires the unstable aws_sdk_unstable cfg
        let http_client = aws_smithy_http_client::Builder::new()
            .tls_provider(Provider::Rustls(CryptoMode::Ring))
            .build_https();

        let config = Config::builder()
            .http_client(http_client)
            .endpoint_url(endpoint)
            .region(Region::new("us-east-1"))
            .credentials_provider(creds)
            .force_path_style(true)
            .build();

        let client = Client::from_conf(config);

        Ok(Self {
            client,
            _endpoint: endpoint.to_string(),
        })
    }

    /// creates a new bucket
    pub async fn create_bucket(&self, bucket: &StorageBucket) -> Result<()> {
        info!("creating bucket: {}", bucket.name);

        self.client
            .create_bucket()
            .bucket(&bucket.name)
            .send()
            .await
            .map_err(|e| {
                error!("failed to create bucket: {}", e);
                ClientError::Operation(format!(
                    "failed to create bucket: {}",
                    e
                ))
            })?;

        info!("bucket created: {}", bucket.name);
        Ok(())
    }

    /// deletes a bucket
    pub async fn delete_bucket(&self, bucket_name: &str) -> Result<()> {
        info!("deleting bucket: {}", bucket_name);

        // first, list and delete all objects. list_objects_v2 returns at
        // most 1000 keys per page, so follow continuation tokens.
        let mut continuation_token: Option<String> = None;
        loop {
            let objects = self
                .client
                .list_objects_v2()
                .bucket(bucket_name)
                .set_continuation_token(continuation_token.take())
                .send()
                .await
                .map_err(|e| {
                    ClientError::Operation(format!(
                        "failed to list objects: {}",
                        e
                    ))
                })?;

            for obj in objects.contents.unwrap_or_default() {
                if let Some(key) = obj.key {
                    self.client
                        .delete_object()
                        .bucket(bucket_name)
                        .key(&key)
                        .send()
                        .await
                        .map_err(|e| {
                            ClientError::Operation(format!(
                                "failed to delete object: {}",
                                e
                            ))
                        })?;
                }
            }

            match objects.next_continuation_token {
                Some(token) if objects.is_truncated.unwrap_or(false) => {
                    continuation_token = Some(token);
                }
                _ => break,
            }
        }

        // now delete the bucket
        self.client
            .delete_bucket()
            .bucket(bucket_name)
            .send()
            .await
            .map_err(|e| {
                error!("failed to delete bucket: {}", e);
                ClientError::Operation(format!(
                    "failed to delete bucket: {}",
                    e
                ))
            })?;

        info!("bucket deleted: {}", bucket_name);
        Ok(())
    }

    /// lists all buckets
    pub async fn list_buckets(&self) -> Result<Vec<String>> {
        let resp = self.client.list_buckets().send().await.map_err(|e| {
            ClientError::Operation(format!("failed to list buckets: {}", e))
        })?;

        let names = resp
            .buckets
            .unwrap_or_default()
            .into_iter()
            .filter_map(|b| b.name)
            .collect();

        Ok(names)
    }

    /// checks if a bucket exists
    pub async fn bucket_exists(&self, bucket_name: &str) -> Result<bool> {
        match self.client.head_bucket().bucket(bucket_name).send().await {
            Ok(_) => Ok(true),
            Err(e) => {
                let err_str = e.to_string();
                if err_str.contains("404") || err_str.contains("NoSuchBucket") {
                    Ok(false)
                } else {
                    Err(ClientError::Operation(format!(
                        "failed to check bucket: {}",
                        e
                    )))
                }
            }
        }
    }

    /// gets bucket size in bytes (approximate)
    pub async fn get_bucket_size(&self, bucket_name: &str) -> Result<u64> {
        let objects = self
            .client
            .list_objects_v2()
            .bucket(bucket_name)
            .send()
            .await
            .map_err(|e| {
                ClientError::Operation(format!("failed to list objects: {}", e))
            })?;

        let size = objects
            .contents
            .unwrap_or_default()
            .into_iter()
            .filter_map(|o| o.size)
            .sum::<i64>() as u64;

        Ok(size)
    }

    /// uploads a file into a bucket
    pub async fn upload_file(
        &self,
        bucket_name: &str,
        key: &str,
        path: &Path,
    ) -> Result<()> {
        let body =
            ByteStream::from_path(path.to_path_buf())
                .await
                .map_err(|e| {
                    ClientError::Operation(format!(
                        "failed to read upload file: {}",
                        e
                    ))
                })?;

        self.client
            .put_object()
            .bucket(bucket_name)
            .key(key)
            .body(body)
            .send()
            .await
            .map_err(|e| {
                ClientError::Operation(format!(
                    "failed to upload object: {}",
                    e
                ))
            })?;

        Ok(())
    }

    /// checks if an object exists inside a bucket
    pub async fn object_exists(
        &self,
        bucket_name: &str,
        key: &str,
    ) -> Result<bool> {
        match self
            .client
            .head_object()
            .bucket(bucket_name)
            .key(key)
            .send()
            .await
        {
            Ok(_) => Ok(true),
            Err(e) => {
                let err_str = e.to_string();
                if err_str.contains("404") || err_str.contains("NoSuchKey") {
                    Ok(false)
                } else {
                    Err(ClientError::Operation(format!(
                        "failed to check object: {}",
                        e
                    )))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_policy_only_names_one_bucket() {
        let policy = scoped_bucket_policy("tenant-a");
        assert!(policy.contains("arn:aws:s3:::tenant-a"));
        assert!(policy.contains("arn:aws:s3:::tenant-a/*"));
        assert!(!policy.contains("arn:aws:s3:::*"));
        assert!(!policy.contains("tenant-b"));
        assert!(!policy.contains("admin:"));
    }

    #[test]
    fn aws_encoding_follows_sigv4_rules() {
        assert_eq!(aws_uri_encode("abc-DEF_123.txt~"), "abc-DEF_123.txt~");
        assert_eq!(aws_uri_encode("a/b c"), "a%2Fb%20c");
        assert_eq!(
            aws_uri_encode_path("/rustfs/admin/v3/add-user"),
            "/rustfs/admin/v3/add-user"
        );
    }

    #[test]
    fn signatures_are_deterministic() {
        let input = SignInput {
            method: "PUT",
            path: "/rustfs/admin/v3/add-user",
            query: &[("accessKey", "ctrbexample")],
            host: "127.0.0.1:9000",
            payload_hash: &hex::encode(Sha256::digest(b"{}")),
            amz_date: "20260101T000000Z",
            date: "20260101",
            access_key: "root",
            secret_key: "secret",
        };
        let first = sign_v4(input);
        let second = sign_v4(SignInput {
            method: "PUT",
            path: "/rustfs/admin/v3/add-user",
            query: &[("accessKey", "ctrbexample")],
            host: "127.0.0.1:9000",
            payload_hash: &hex::encode(Sha256::digest(b"{}")),
            amz_date: "20260101T000000Z",
            date: "20260101",
            access_key: "root",
            secret_key: "secret",
        });
        assert_eq!(first, second);
        assert!(first.starts_with(
            "AWS4-HMAC-SHA256 Credential=root/20260101/us-east-1/s3/aws4_request"
        ));
        assert!(!first.contains("secret"));
    }
}
