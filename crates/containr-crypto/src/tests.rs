use std::io::Cursor;
use std::sync::Arc;

use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{
    ClientConfig, ClientConnection, NamedGroup, RootCertStore, ServerConfig,
    ServerConnection,
};

use crate::{kx_group_names, offers_hybrid, provider, X25519MLKEM768};

#[test]
fn provider_prefers_hybrid_and_keeps_classical_fallbacks() {
    let provider = provider();

    assert!(offers_hybrid(&provider));
    assert_eq!(
        provider.kx_groups.first().map(|group| group.name()),
        Some(NamedGroup::X25519MLKEM768)
    );
    assert!(provider
        .kx_groups
        .iter()
        .any(|group| group.name() == NamedGroup::X25519));
    assert!(provider
        .kx_groups
        .iter()
        .any(|group| group.name() == NamedGroup::secp256r1));
    assert!(kx_group_names(&provider)
        .first()
        .is_some_and(|name| name == "X25519MLKEM768"));
    assert!(provider.cipher_suites.iter().all(|suite| !matches!(
        suite.suite(),
        rustls::CipherSuite::TLS13_AES_128_GCM_SHA256
            | rustls::CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256
            | rustls::CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256
    )));
}

#[test]
fn hybrid_key_share_round_trip_uses_standard_layout() {
    let client = X25519MLKEM768
        .start()
        .expect("client key exchange should start");
    assert_eq!(client.group(), NamedGroup::X25519MLKEM768);
    assert_eq!(client.pub_key().len(), 1184 + 32);
    assert_eq!(
        client
            .hybrid_component()
            .map(|(group, share)| (group, share.len())),
        Some((NamedGroup::X25519, 32))
    );

    let server = X25519MLKEM768
        .start_and_complete(client.pub_key())
        .expect("server should accept the hybrid client share");
    assert_eq!(server.group, NamedGroup::X25519MLKEM768);
    assert_eq!(server.pub_key.len(), 1088 + 32);

    let client_secret = client
        .complete(&server.pub_key)
        .expect("client should accept the hybrid server share");
    assert_eq!(client_secret.secret_bytes(), server.secret.secret_bytes());
    assert_eq!(client_secret.secret_bytes().len(), 32 + 32);
}

#[test]
fn malformed_hybrid_shares_are_rejected() {
    assert!(X25519MLKEM768.start_and_complete(&[0; 1184 + 31]).is_err());
    assert!(X25519MLKEM768.start_and_complete(&[0; 1184 + 33]).is_err());

    let client = X25519MLKEM768
        .start()
        .expect("client key exchange should start");
    assert!(client.complete(&[0; 1088 + 31]).is_err());

    let client = X25519MLKEM768
        .start()
        .expect("client key exchange should start");
    assert!(client.complete(&[0; 1088 + 33]).is_err());
}

#[test]
fn rustls_handshake_negotiates_hybrid_group() {
    let (cert, key) = test_certificate();
    let client_provider = provider();
    let server_provider = provider();
    let (mut client, mut server) =
        connections(client_provider, server_provider, cert, key);
    complete_handshake(&mut client, &mut server);

    assert_eq!(
        client
            .negotiated_key_exchange_group()
            .map(|group| group.name()),
        Some(NamedGroup::X25519MLKEM768)
    );
    assert_eq!(
        server
            .negotiated_key_exchange_group()
            .map(|group| group.name()),
        Some(NamedGroup::X25519MLKEM768)
    );
}

#[test]
fn rustls_handshake_falls_back_to_x25519_for_classical_client() {
    let (cert, key) = test_certificate();
    let client_provider = rustls::crypto::ring::default_provider();
    let server_provider = provider();
    let (mut client, mut server) =
        connections(client_provider, server_provider, cert, key);
    complete_handshake(&mut client, &mut server);

    assert_eq!(
        client
            .negotiated_key_exchange_group()
            .map(|group| group.name()),
        Some(NamedGroup::X25519)
    );
    assert_eq!(
        server
            .negotiated_key_exchange_group()
            .map(|group| group.name()),
        Some(NamedGroup::X25519)
    );
}

#[test]
fn rustls_handshake_falls_back_to_x25519_for_classical_server() {
    let (cert, key) = test_certificate();
    let client_provider = provider();
    let server_provider = rustls::crypto::ring::default_provider();
    let (mut client, mut server) =
        connections(client_provider, server_provider, cert, key);
    complete_handshake(&mut client, &mut server);

    assert_eq!(
        client
            .negotiated_key_exchange_group()
            .map(|group| group.name()),
        Some(NamedGroup::X25519)
    );
    assert_eq!(
        server
            .negotiated_key_exchange_group()
            .map(|group| group.name()),
        Some(NamedGroup::X25519)
    );
}

fn test_certificate() -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    let certified =
        rcgen::generate_simple_self_signed(vec!["localhost".to_string()])
            .expect("test certificate should be generated");
    let cert = certified.cert.der().clone();
    (cert, certified.signing_key.into())
}

fn connections(
    client_provider: CryptoProvider,
    server_provider: CryptoProvider,
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
) -> (ClientConnection, ServerConnection) {
    let mut roots = RootCertStore::empty();
    roots
        .add(cert.clone())
        .expect("test root certificate should be valid");

    let client_config =
        ClientConfig::builder_with_provider(Arc::new(client_provider))
            .with_safe_default_protocol_versions()
            .expect("client protocol versions should be valid")
            .with_root_certificates(roots)
            .with_no_client_auth();
    let server_config =
        ServerConfig::builder_with_provider(Arc::new(server_provider))
            .with_safe_default_protocol_versions()
            .expect("server protocol versions should be valid")
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .expect("test certificate should configure the server");

    let server_name = ServerName::try_from("localhost")
        .expect("test server name should be valid");
    let client = ClientConnection::new(Arc::new(client_config), server_name)
        .expect("client connection should be created");
    let server = ServerConnection::new(Arc::new(server_config))
        .expect("server connection should be created");
    (client, server)
}

fn complete_handshake(
    client: &mut ClientConnection,
    server: &mut ServerConnection,
) {
    while client.is_handshaking() || server.is_handshaking() {
        transfer_client_to_server(client, server);
        server
            .process_new_packets()
            .expect("server should process client messages");
        transfer_server_to_client(server, client);
        client
            .process_new_packets()
            .expect("client should process server messages");
    }
}

fn transfer_client_to_server(
    client: &mut ClientConnection,
    server: &mut ServerConnection,
) {
    let mut buffer = Cursor::new(Vec::new());
    while client.wants_write() {
        let written = client
            .write_tls(&mut buffer)
            .expect("writing tls into memory should not fail");
        if written == 0 {
            break;
        }
    }
    buffer.set_position(0);
    while buffer.position() < buffer.get_ref().len() as u64 {
        let read = server
            .read_tls(&mut buffer)
            .expect("reading tls from memory should not fail");
        if read == 0 {
            break;
        }
    }
}

fn transfer_server_to_client(
    server: &mut ServerConnection,
    client: &mut ClientConnection,
) {
    let mut buffer = Cursor::new(Vec::new());
    while server.wants_write() {
        let written = server
            .write_tls(&mut buffer)
            .expect("writing tls into memory should not fail");
        if written == 0 {
            break;
        }
    }
    buffer.set_position(0);
    while buffer.position() < buffer.get_ref().len() as u64 {
        let read = client
            .read_tls(&mut buffer)
            .expect("reading tls from memory should not fail");
        if read == 0 {
            break;
        }
    }
}
