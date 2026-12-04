# Post-quantum cryptography

containr prefers post-quantum hybrid key exchange for TLS, while keeping
classical key exchange as an interoperability fallback. This protects TLS
traffic against harvest-now/decrypt-later attacks only when both endpoints
support and negotiate the hybrid group.

## TLS key exchange

The rustls process default is a custom provider built in
`crates/containr-crypto`:

1. `X25519MLKEM768` is offered first. This hybrid combines ML-KEM-768 with
   X25519; an attacker must break both constructions to recover the session
   secret. The wire format uses the standardized ordering: the ML-KEM-768
   share first, then the X25519 share.
2. ring's classical groups remain enabled as fallbacks, so TLS still works
   with clients and servers that do not implement ML-KEM.
3. ML-KEM-768 comes from the RustCrypto `ml-kem` crate. X25519, cipher
   suites, certificate verification, randomness, and certificate key loading
   continue to use ring. aws-lc and OpenSSL are not used.
4. The hybrid group is TLS 1.3-only. TLS 1.2 and every classical fallback
   remain vulnerable to a future large fault-tolerant quantum computer.

AES-128 cipher suites are removed from the containr provider. The remaining
TLS symmetric ciphers use 256-bit keys: AES-256-GCM or ChaCha20-Poly1305.
Their TLS hashes are SHA-384 or SHA-256.

## TLS paths covered

Both executables install the provider before networking starts:

- `containr` installs it in `crates/containr/src/main.rs`.
- `containr-cmd` installs it in `crates/containr-cmd/src/main.rs`.

That process default is used by the pingora reverse proxy's server-side TLS
and upstream TLS clients, by reqwest clients, and by instant-acme's
hyper-rustls client. Negotiation with a peer still depends on that peer:
browsers, Let's Encrypt, GitHub, registries, and other upstreams only get
post-quantum protection when they offer `X25519MLKEM768` too.

`/api/system/info` reports the enabled key-exchange groups in preference
order. This is an enabled/offered status, not proof that any particular
connection negotiated the hybrid group.

## Release signatures

Release binaries are signed with ML-DSA-65 (FIPS 204) using the pure-Rust
RustCrypto `ml-dsa` implementation. The updater verifies the signature over
the exact binary bytes with a public key embedded in containr before the
binary is allowed to replace the running executable. Private signing keys
are 32-byte ML-DSA seeds held outside the repository (the release workflow
reads it from the `CONTAINR_RELEASE_SIGNING_KEY` secret). Builds with an
empty public-key file skip verification with a warning; the escape hatch and rotation procedure are documented in
`docs/updates.md`. This is independent of TLS certificates and does not use
OpenSSL or aws-lc.

## Symmetric cryptography and hashes

- Secrets at rest use AES-256-GCM with random 96-bit nonces. AES-256 is the
  desired post-quantum symmetric size: Grover's algorithm still leaves about
  128 bits of effective brute-force resistance.
- The at-rest key derivation uses SHA-256 over a high-entropy generated
  secret. SHA-256 meets the 256-bit hash floor used in this audit.
- New dashboard session, API-session, and container-exec JWTs are signed with
  HS512. HS256 tokens issued before the migration remain valid until they
  expire, so existing sessions are not revoked by the upgrade.
- Login-gate passes and cookies likewise use HS512 for new tokens and accept
  legacy HS256 tokens until expiry.
- API tokens are 256 bits of randomness and are stored as SHA-256 hashes.
- GitHub webhook verification uses HMAC-SHA256 because that is GitHub's
  `X-Hub-Signature-256` contract. It cannot be changed unilaterally, but it
  is already a 256-bit symmetric construction.
- RustFS/S3 signing uses AWS SigV4 HMAC-SHA256 because that is the protocol.

## Certificates and asymmetric authentication

Post-quantum key exchange does not make certificates post-quantum. Public
TLS certificates, ACME account keys, and certificate verification still use
classical RSA/ECDSA/Ed25519 because browsers, certificate authorities, and
rustls/webpki do not yet accept ML-DSA certificate chains for ordinary
public HTTPS.

rcgen exposes ML-DSA only through its aws-lc backend. containr forbids
aws-lc and uses ring, so ML-DSA certificates are not available through the
current supported backend. They are also deliberately not forced on public
certificates: browsers and Let's Encrypt do not accept them today. This is
less urgent than key exchange for harvest-now/decrypt-later risk, because
certificate authentication must resist attack during the connection rather
than years later, but it is not post-quantum.

GitHub App authentication uses RS256 because GitHub requires it. This cannot
be post-quantum until GitHub supports another algorithm.

## Known gaps

- `aws-smithy-http-client` builds its own ring-only rustls provider when
  `CryptoMode::Ring` is selected. Its custom-provider variant is behind the
  AWS SDK's unstable cfg, so containr does not rely on it. HTTPS calls from
  the RustFS management client therefore use classical key exchange. The
  default RustFS management endpoint is loopback plain HTTP
  (`http://127.0.0.1:9000`), where TLS is not involved; operators who
  configure an HTTPS RustFS endpoint should understand this limitation.
- Any TLS peer that does not implement `X25519MLKEM768` negotiates a
  classical fallback group. There is no way for containr alone to make those
  connections post-quantum without breaking interoperability.
- TLS 1.2 is still enabled for compatibility and never uses the hybrid
  group.
- ACME certificate keys and public certificates remain classical for the
  ecosystem reasons described above.

## Tests

`crates/containr-crypto` contains release-signature round-trip, tamper and
wrong-key tests, plus in-memory rustls handshake tests covering:

- successful `X25519MLKEM768` negotiation;
- the standardized hybrid key-share sizes, ordering, and shared-secret
  round trip;
- fallback to X25519 when either peer is classical-only;
- retention of classical fallback groups and removal of AES-128 cipher
  suites.
