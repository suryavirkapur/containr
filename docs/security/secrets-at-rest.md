# Secrets at rest design note

Status: proposal only. This document intentionally does not implement
encryption for service environment variables, build arguments, or database
snapshots. A key-management decision is required first.

## Scope

Registry credentials, Cloudflare credentials, and several integration secrets
already use the existing authenticated encryption helper. Service environment
variables, build arguments, deployment snapshots, and database backups can
still contain plaintext application secrets. These should move behind one
envelope-encryption design rather than adding independent formats.

## Proposed key source

Use a root key encryption key (KEK) outside the SQLite database, in this order
of preference:

1. a cloud KMS key or instance metadata identity when containr is deployed on
   a cloud provider;
2. an operator-provided key file mounted with `0600` permissions outside the
   data directory and excluded from backups;
3. for small single-node installations, a generated local key file protected
   by filesystem permissions, with clear documentation that host root access
   still implies secret access.

The process should never print or log the KEK. Losing it makes encrypted rows
unrecoverable, so the operator documentation must cover backup and disaster
recovery of the key separately from the database.

## Envelope format

Do not encrypt every value directly with the KEK. Generate one random data
encryption key (DEK) per application or snapshot. Encrypt values with the DEK
using XChaCha20-Poly1305 or AES-256-GCM, then encrypt the DEK with the KEK.

A serialized value should be versioned and self-describing, for example:

```text
enc:v2:<key-id>:<wrapped-dek-id>:<base64 nonce>:<base64 ciphertext>
```

The ciphertext payload should additionally bind context as associated data,
such as `service-env`, service id, key name, and schema version. This prevents
copying one encrypted value into another service or field and having it
decrypt successfully.

## Migration

1. Introduce key loading and a ciphertext format that can coexist with
   plaintext.
2. At startup, scan plaintext secret-bearing rows and encrypt them in small
   transactions. Record a migration marker only after every row is rewritten.
3. Keep decryption support for the preceding plaintext format for one release
   so a failed migration can be diagnosed, but never write plaintext again.
4. Database snapshots and backups are special cases because SQLite copies the
   whole file. After migration the database itself is protected, but any older
   backup remains plaintext and must be documented as sensitive.
5. Prefer deleting plaintext build/environment copies from deployment snapshot
   JSON or storing only ciphertext there. Rollback must use the same key id
   captured in the snapshot metadata.

## Rotation

Rotation needs two distinct operations:

- KEK rotation: decrypt each wrapped DEK with the old KEK and re-wrap it with
  the new KEK. Application secrets do not need to be re-encrypted.
- DEK rotation: decrypt and re-encrypt application data. This can be lazily
  scoped per application, with a background job completing any remaining rows.

Keep the old KEK available until every wrapped DEK has a new key id. Record
key id, creation time, and rotation status in a local metadata table. Never
store the KEK itself in that table.

## Operational notes

- Redaction remains necessary even after encryption: ciphertext must not be
  shown as if it were a usable value.
- Secret reveal endpoints should stay write/read-owner only and be audited.
- Root on the host, memory inspection, and compromised backups of both the
  database and key remain outside this design's protection boundary.

## Dockerfile build arguments

Values marked secret in service build arguments are never passed as ordinary
Docker build-args, because classic build-args persist in image metadata and
history. The current Docker API build path does not support BuildKit secret
mounts, so secret-marked build arguments are withheld from builds and the
deployment log notes that they were not passed. Use runtime environment
variables for secrets, or arrange for the Dockerfile to use non-secret build
configuration only.

## Build network access

Builds run with Docker build networking set to `none` by default, so `RUN`
steps cannot reach the internet, the host, or other containers. Steps that
download packages (`npm ci`, `apt-get install`, `cargo build`) fail without
it. Turn on "Network access during builds" in the service's settings, or send
`build_network: true` in the API, to run that service's builds on Docker's
default network. Only do this for Dockerfiles you trust: their `RUN` steps can
then reach the internet, the host, and published ports.
