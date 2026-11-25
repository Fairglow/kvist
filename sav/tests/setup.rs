use std::{
    fs,
    io::{BufRead, BufReader, Cursor, Read, Write},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    sync::mpsc,
    thread,
    time::Duration,
};

use sav::{
    ModelProfile, SetupOptions, collect_profile, collect_profile_with_options,
    registry::{Backend, ResolvedProfile},
    render_command, run_registry_setup, verify_profile,
};
use tempfile::TempDir;

fn serve_llama_setup() -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake llama-server");
    let address = listener.local_addr().expect("fake llama-server address");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for body in [
            r#"{"object":"list","data":[{"id":"small-model"},{"id":"Qwen3.8-9B-Q4_K_M"},{"id":"42"}]}"#,
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"OK"}}]}"#,
        ] {
            let (mut stream, _) = listener.accept().expect("accept setup request");
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("bound setup request read");
            let mut reader = BufReader::new(&mut stream);
            let mut headers = String::new();
            let mut content_length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).expect("read request header") == 0 || line == "\r\n"
                {
                    break;
                }
                if let Some(length) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    content_length = length.trim().parse().expect("request content length");
                }
                headers.push_str(&line);
            }
            let mut request_body = vec![0; content_length];
            reader
                .read_exact(&mut request_body)
                .expect("read request body");
            headers.push_str(&String::from_utf8(request_body).expect("UTF-8 request"));
            let _ = sender.send(headers);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .expect("write setup response");
        }
    });
    (format!("http://{address}"), receiver)
}

fn setup_llama_registry(input: String) -> (ResolvedProfile, String) {
    let workspace = TempDir::new().expect("workspace");
    let mut writer = Vec::new();
    let profile = run_registry_setup(
        &mut Cursor::new(input),
        &mut writer,
        workspace.path(),
        &workspace.path().join("profiles.toml"),
        SetupOptions::default(),
    )
    .expect("qualify and save discovered llama-server profile");
    (
        profile,
        String::from_utf8(writer).expect("UTF-8 setup output"),
    )
}

#[test]
fn rejects_non_loopback_discovery_urls_without_starting_a_provider() {
    let mut reader = Cursor::new("2\nfile:///etc/passwd\n");
    let mut writer = Vec::new();

    let error = collect_profile(&mut reader, &mut writer, std::path::Path::new("."))
        .expect_err("reject local-file URL");

    assert!(error.to_string().contains("loopback"));
    assert!(
        String::from_utf8(writer)
            .expect("UTF-8 setup output")
            .contains("http://127.0.0.1:9931")
    );
}

#[test]
fn verification_refuses_before_spawning_without_host_acknowledgement() {
    let workspace = TempDir::new().expect("workspace");
    let marker = workspace.path().join("executed");
    let provider = workspace.path().join("provider.sh");
    fs::write(
        &provider,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .expect("write provider");
    fs::set_permissions(&provider, fs::Permissions::from_mode(0o700))
        .expect("make provider executable");
    let profile = ModelProfile {
        name: "refused".to_owned(),
        provider: "custom-script".to_owned(),
        command: format!("{} '{{prompt}}'", provider.display()),
    };

    let error = verify_profile(&profile, "test", workspace.path(), false)
        .expect_err("host acknowledgement required");

    assert!(error.to_string().contains("--allow-host-execution"));
    assert!(!marker.exists());
}

#[test]
fn llama_server_default_json_encodes_the_rendered_prompt() {
    let mut reader = Cursor::new("2\nhttp://127.0.0.1:1\n2\nmodel\n\n\n");
    let mut writer = Vec::new();

    let profile = collect_profile_with_options(
        &mut reader,
        &mut writer,
        std::path::Path::new("."),
        SetupOptions {
            force: true,
            ..Default::default()
        },
    )
    .expect("collect llama-server profile");
    let (program, arguments) = render_command(
        &profile.command,
        "Say \"hello\"\nnext",
        &[],
        std::path::Path::new("."),
    )
    .expect("render llama-server command");
    assert_eq!(program, "curl");
    assert_eq!(arguments.first().map(String::as_str), Some("--disable"));

    let json_index = arguments
        .iter()
        .position(|argument| argument == "--json")
        .expect("curl JSON argument");
    assert!(arguments[json_index + 1].contains("\"content\":\"Say \\\"hello\\\"\\nnext\""));
}

#[test]
fn llama_server_lists_models_and_keeps_profile_name_separate() {
    let (endpoint, requests) = serve_llama_setup();
    let (profile, output) = setup_llama_registry(format!("2\n{endpoint}\n2\nlocal-qwen\n"));
    assert_eq!(profile.name, "local-qwen");
    let Backend::Native(model) = profile.profile.backend else {
        panic!("expected native llama-server profile");
    };
    assert_eq!(model.provider, sav::LocalModelProvider::LlamaServer);
    assert_eq!(model.model, "Qwen3.8-9B-Q4_K_M");
    assert!(output.contains("Available llama-server models:"));
    assert!(output.contains("2) Qwen3.8-9B-Q4_K_M"));
    assert!(
        requests
            .recv_timeout(Duration::from_secs(2))
            .expect("models request")
            .starts_with("GET /v1/models ")
    );
    let qualification = requests
        .recv_timeout(Duration::from_secs(2))
        .expect("qualification request");
    assert!(qualification.starts_with("POST /v1/chat/completions "));
    assert!(qualification.contains(r#""content":"Reply with exactly: OK""#));
    assert!(qualification.contains(r#""model":"Qwen3.8-9B-Q4_K_M""#));
}

#[test]
fn llama_server_keeps_explicit_default_when_discovery_is_unavailable() {
    let mut reader = Cursor::new("2\nhttp://127.0.0.1:1\n\nllama-default\n\n");
    let mut writer = Vec::new();

    let profile = collect_profile_with_options(
        &mut reader,
        &mut writer,
        std::path::Path::new("."),
        SetupOptions {
            force: true,
            ..Default::default()
        },
    )
    .expect("collect default llama-server profile");
    let (_, arguments) = render_command(&profile.command, "hello", &[], std::path::Path::new("."))
        .expect("render default llama-server command");

    assert_eq!(profile.name, "llama-default");
    assert!(
        arguments
            .iter()
            .any(|argument| argument.contains("\"model\":\"default\""))
    );
}

#[test]
fn llama_server_accepts_an_advertised_numeric_model_id() {
    let (endpoint, _) = serve_llama_setup();
    let (profile, _) = setup_llama_registry(format!("2\n{endpoint}\n3\nnumeric-model\n"));
    let Backend::Native(model) = profile.profile.backend else {
        panic!("expected native llama-server profile");
    };
    assert_eq!(model.model, "42");
}

#[test]
fn llama_server_rejects_zero_for_forced_list_selection() {
    let (endpoint, _) = serve_llama_setup();
    let input = format!("2\n{endpoint}\n#0\n");
    let mut reader = Cursor::new(input);
    let mut writer = Vec::new();

    let error = collect_profile(&mut reader, &mut writer, std::path::Path::new("."))
        .expect_err("reject zero-based list selection");

    assert!(error.to_string().contains("number from 1 to 4"));
}

#[test]
fn llama_server_rejects_template_tokens_in_manual_model_ids() {
    let mut reader = Cursor::new("2\nhttp://127.0.0.1:1\n2\nx{prompt_json}y\n");
    let mut writer = Vec::new();

    let error = collect_profile(&mut reader, &mut writer, std::path::Path::new("."))
        .expect_err("reject template-bearing model ID");

    assert!(error.to_string().contains("without braces"));
}

#[test]
fn rejects_quoted_manual_model_ids_that_would_escape_the_template() {
    let mut reader = Cursor::new("2\nhttp://127.0.0.1:1\n2\n' --single-turn\n");
    let mut writer = Vec::new();

    let error = collect_profile(&mut reader, &mut writer, std::path::Path::new("."))
        .expect_err("reject quote-bearing model ID");

    assert!(error.to_string().contains("without braces or quotes"));
}

#[test]
fn ollama_default_materializes_the_selected_endpoint() {
    let mut reader = Cursor::new("3\nhttp://127.0.0.1:1\n1\n\n\n");
    let mut writer = Vec::new();

    let profile = collect_profile_with_options(
        &mut reader,
        &mut writer,
        std::path::Path::new("."),
        SetupOptions {
            force: true,
            ..Default::default()
        },
    )
    .expect("collect Ollama profile");
    let (program, arguments) =
        render_command(&profile.command, "hello", &[], std::path::Path::new("."))
            .expect("render Ollama command");

    assert_eq!(program, "env");
    assert_eq!(arguments[0], "OLLAMA_HOST=http://127.0.0.1:1");
    assert_eq!(&arguments[1..], ["ollama", "run", "llama3.1:8b", "hello"]);
}
