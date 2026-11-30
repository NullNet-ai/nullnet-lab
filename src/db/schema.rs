// Mirrors src/db/migrations — regenerate by hand whenever a migration
// changes these tables (same convention as nullnet-server's schema.rs).

diesel::table! {
    backends (id) {
        id -> Text,
        name -> Text,
        kind -> Text,
        api_url -> Text,
        credential_enc -> Text,
        config -> Text,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    builds (id) {
        id -> Text,
        git_ref -> Text,
        commit_sha -> Nullable<Text>,
        status -> Text,
        artifact_path -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
        error_message -> Nullable<Text>,
    }
}

diesel::table! {
    build_steps (id) {
        id -> Text,
        build_id -> Text,
        seq -> Integer,
        name -> Text,
        status -> Text,
        output -> Text,
        started_at -> Nullable<BigInt>,
        finished_at -> Nullable<BigInt>,
    }
}

diesel::table! {
    topologies (id) {
        id -> Text,
        name -> Text,
        current_build_id -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
        deploy_status -> Nullable<Text>,
        deploy_log -> Text,
        deploy_error -> Nullable<Text>,
        deployed_at -> Nullable<BigInt>,
        ca_cert_pem_enc -> Nullable<Text>,
        net_type -> Nullable<Text>,
        ingress_tcp_ports -> Nullable<Text>,
        ingress_udp_ports -> Nullable<Text>,
        egress_tcp_ports -> Nullable<Text>,
        egress_udp_ports -> Nullable<Text>,
    }
}

diesel::table! {
    nodes (id) {
        id -> Text,
        backend_id -> Text,
        topology_id -> Nullable<Text>,
        name -> Text,
        runs_server -> Bool,
        runs_proxy -> Bool,
        status -> Text,
        remote_ref -> Nullable<Text>,
        ip -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
        ssh_public_key -> Nullable<Text>,
        ssh_private_key_enc -> Nullable<Text>,
        log -> Text,
        error_message -> Nullable<Text>,
    }
}

diesel::table! {
    secrets (topology_id) {
        topology_id -> Text,
        jwt_signing_key_enc -> Text,
        mfa_encryption_key_enc -> Text,
        cert_encryption_key_enc -> Text,
        created_at -> BigInt,
        admin_username -> Text,
        admin_password_enc -> Nullable<Text>,
    }
}

diesel::table! {
    // Singleton: exactly one row, id fixed at 1 (enforced by a CHECK in the
    // migration) — the operator's persisted choice of Builder kind.
    builder_config (id) {
        id -> Integer,
        kind -> Text,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    stacks (id) {
        id -> Text,
        topology_id -> Text,
        node_id -> Nullable<Text>,
        name -> Text,
        compose_yaml -> Text,
        status -> Text,
        log -> Text,
        error_message -> Nullable<Text>,
        applied_at -> Nullable<BigInt>,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    golden_templates (id) {
        id -> Text,
        backend_id -> Text,
        status -> Text,
        vmid -> Nullable<BigInt>,
        log -> Text,
        error_message -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::joinable!(topologies -> builds (current_build_id));
diesel::joinable!(nodes -> backends (backend_id));
diesel::joinable!(nodes -> topologies (topology_id));
diesel::joinable!(secrets -> topologies (topology_id));
diesel::joinable!(golden_templates -> backends (backend_id));
diesel::joinable!(build_steps -> builds (build_id));
diesel::joinable!(stacks -> topologies (topology_id));
diesel::joinable!(stacks -> nodes (node_id));

diesel::allow_tables_to_appear_in_same_query!(
    backends,
    builds,
    build_steps,
    topologies,
    nodes,
    secrets,
    builder_config,
    golden_templates,
    stacks,
);

diesel::table! {
    ci_preset (singleton) {
        singleton -> Integer,
        topology_id -> Text,
    }
}
