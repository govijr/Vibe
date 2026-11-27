//! Finding what a project can run without asking the agent.
//!
//! Looks at the project folder and each folder directly inside it for the
//! files common stacks leave behind (package.json, Cargo.toml, manage.py,
//! go.mod…) and turns each into a run target. It's a best guess: targets
//! the agent saves with `run_configure` take precedence, and the agent can
//! always be asked to fix one.
//!
//! Dev servers print their address, so detected targets leave `url` empty
//! and Run opens whatever local address shows up in the output.

use std::path::Path;

use serde_json::Value;

use super::Target;

/// Folders that never hold a project of their own.
const SKIP: [&str; 12] = ["node_modules", "target", "dist", "build", "out", "vendor", "venv", "env", "__pycache__", "coverage", "Pods", "DerivedData"];

/// Everything runnable in the project, root first, then its folders by name.
pub fn detect(workspace: &Path) -> Vec<Target> {
    let mut found = detect_in(workspace, None);
    let mut dirs: Vec<String> = std::fs::read_dir(workspace)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.') && !SKIP.contains(&n.as_str()))
        .collect();
    dirs.sort();
    for d in dirs {
        found.extend(detect_in(&workspace.join(&d), Some(&d)));
    }
    found
}

/// The targets in one folder. `sub` is its name when it isn't the root:
/// commands then `cd` into it first, and targets are named after it.
fn detect_in(dir: &Path, sub: Option<&str>) -> Vec<Target> {
    let has = |f: &str| dir.join(f).exists();
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    let folder = sub.map(str::to_string).or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
    let mut out: Vec<(String, String, Option<String>)> = Vec::new(); // (kind, command, url)

    // ---- JavaScript / TypeScript ----
    if has("package.json") {
        if let Some(t) = node(dir, &read("package.json")) {
            out.push(t);
        }
    } else if has("deno.json") || has("deno.jsonc") {
        let cfg = read(if has("deno.json") { "deno.json" } else { "deno.jsonc" });
        if let Ok(v) = serde_json::from_str::<Value>(&cfg) {
            if let Some(task) = ["dev", "start"].into_iter().find(|t| v["tasks"].get(*t).is_some()) {
                out.push(("Deno".into(), format!("deno task {task}"), None));
            }
        }
    }

    // ---- Rust ----
    if has("Cargo.toml") {
        let toml = read("Cargo.toml");
        if toml.contains("[package]") && (has("src/main.rs") || toml.contains("[[bin]]")) {
            let server = ["axum", "actix-web", "rocket", "warp", "poem", "tide"].iter().any(|d| has_dep_line(&toml, d));
            out.push((if server { "Rust server" } else { "Rust" }.into(), "cargo run".into(), None));
        }
    }

    // ---- Python ----
    let py = if has(".venv/bin/python") {
        ".venv/bin/python"
    } else if has("venv/bin/python") {
        "venv/bin/python"
    } else {
        "python3"
    };
    let reqs = format!("{}\n{}\n{}", read("requirements.txt"), read("pyproject.toml"), read("Pipfile")).to_lowercase();
    if has("manage.py") {
        out.push(("Django".into(), format!("{py} manage.py runserver"), None));
    } else if let Some(entry) = ["app.py", "main.py", "server.py", "streamlit_app.py"].into_iter().find(|f| has(f)) {
        let source = read(entry);
        let module = entry.trim_end_matches(".py");
        if reqs.contains("streamlit") || source.contains("import streamlit") {
            out.push(("Streamlit".into(), format!("{py} -m streamlit run {entry}"), None));
        } else if reqs.contains("fastapi") || source.contains("FastAPI(") {
            out.push(("FastAPI".into(), format!("{py} -m uvicorn {module}:app --reload"), None));
        } else if reqs.contains("flask") || source.contains("Flask(") {
            out.push(("Flask".into(), format!("{py} -m flask --app {module} run --debug"), None));
        } else if reqs.contains("gradio") || source.contains("import gradio") {
            out.push(("Gradio".into(), format!("{py} {entry}"), None));
        } else if !has("package.json") {
            out.push(("Python".into(), format!("{py} {entry}"), None));
        }
    }

    // ---- Go, Ruby, Swift, Elixir ----
    if has("go.mod") && (has("main.go") || has("cmd")) {
        out.push(("Go".into(), "go run .".into(), None));
    }
    if has("Gemfile") && has("bin/rails") {
        out.push(("Rails".into(), "bin/rails server".into(), None));
    }
    if has("Package.swift") && read("Package.swift").contains(".executableTarget") {
        out.push(("Swift".into(), "swift run".into(), None));
    }
    if has("mix.exs") && read("mix.exs").contains(":phoenix") {
        out.push(("Phoenix".into(), "mix phx.server".into(), None));
    }

    // ---- Fallbacks, only when nothing above matched ----
    if out.is_empty() {
        if has("docker-compose.yml") || has("compose.yaml") || has("docker-compose.yaml") || has("compose.yml") {
            out.push(("Docker Compose".into(), "docker compose up".into(), None));
        } else if let Some(t) = make_target(&read("Makefile")) {
            out.push(("Make".into(), format!("make {t}"), None));
        } else if has("index.html") {
            out.push(("Static site".into(), "python3 -m http.server 8000".into(), Some("http://localhost:8000".into())));
        }
    }

    let several = out.len() > 1;
    out.into_iter()
        .map(|(kind, command, url)| Target {
            name: if several { format!("{folder} · {kind}") } else { folder.clone() },
            command: match sub {
                Some(d) => format!("cd {} && {command}", shell_quote(d)),
                None => command,
            },
            url,
            kind: Some(kind),
            detected: true,
        })
        .collect()
}

/// A Node project's dev server: the framework, command and default URL.
fn node(dir: &Path, package: &str) -> Option<(String, String, Option<String>)> {
    let v: Value = serde_json::from_str(package).ok()?;
    let script = ["dev", "start", "serve"].into_iter().find(|s| v["scripts"].get(*s).and_then(Value::as_str).is_some())?;
    let dep = |name: &str| v["dependencies"].get(name).is_some() || v["devDependencies"].get(name).is_some();
    let kind = [
        ("next", "Next.js"),
        ("nuxt", "Nuxt"),
        ("@remix-run/dev", "Remix"),
        ("@sveltejs/kit", "SvelteKit"),
        ("astro", "Astro"),
        ("@angular/core", "Angular"),
        ("gatsby", "Gatsby"),
        ("expo", "Expo"),
        ("electron", "Electron"),
        ("react-scripts", "Create React App"),
        ("vite", "Vite"),
        ("@nestjs/core", "NestJS"),
        ("express", "Express"),
        ("fastify", "Fastify"),
        ("hono", "Hono"),
        ("koa", "Koa"),
    ]
    .into_iter()
    .find(|(d, _)| dep(d))
    .map(|(_, k)| k)
    .unwrap_or("Node");

    let has = |f: &str| dir.join(f).exists();
    let (pm, run) = if has("bun.lockb") || has("bun.lock") {
        ("bun", format!("bun run {script}"))
    } else if has("pnpm-lock.yaml") {
        ("pnpm", format!("pnpm {script}"))
    } else if has("yarn.lock") {
        ("yarn", format!("yarn {script}"))
    } else {
        ("npm", if script == "start" { "npm start".into() } else { format!("npm run {script}") })
    };
    // A fresh checkout has no node_modules yet.
    let command = if has("node_modules") { run } else { format!("{pm} install && {run}") };
    Some((kind.into(), command, None))
}

/// Whether a Cargo.toml lists `name` as a dependency.
fn has_dep_line(toml: &str, name: &str) -> bool {
    toml.lines().any(|l| {
        let l = l.trim_start();
        l.strip_prefix(name).is_some_and(|rest| rest.trim_start().starts_with('=') || rest.starts_with('.'))
    })
}

/// A Makefile's `dev`, `run`, `serve` or `start` target, if it has one.
fn make_target(makefile: &str) -> Option<&'static str> {
    ["dev", "run", "serve", "start"].into_iter().find(|t| makefile.lines().any(|l| l.starts_with(&format!("{t}:"))))
}

fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> std::path::PathBuf {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("gx-detect-{n}-{}", files.len()));
        for (path, text) in files {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        dir
    }

    fn summary(dir: &Path) -> Vec<(String, String, String)> {
        detect(dir).into_iter().map(|t| (t.name, t.kind.unwrap_or_default(), t.command)).collect()
    }

    #[test]
    fn rust_app_with_a_vite_site() {
        let dir = project(&[
            ("Cargo.toml", "[package]\nname = \"gx\"\n\n[dependencies]\nserde = \"1\"\n"),
            ("src/main.rs", "fn main() {}"),
            ("site/package.json", r#"{"scripts":{"dev":"vite"},"devDependencies":{"vite":"^5"}}"#),
            ("site/node_modules/.keep", ""),
            ("target/debug/package.json", r#"{"scripts":{"dev":"x"}}"#),
        ]);
        let root = dir.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(
            summary(&dir),
            vec![(root, "Rust".into(), "cargo run".into()), ("site".into(), "Vite".into(), "cd site && npm run dev".into())]
        );
    }

    #[test]
    fn node_frameworks_and_package_managers() {
        let dir = project(&[
            ("web/package.json", r#"{"scripts":{"dev":"next dev"},"dependencies":{"next":"15","react":"19"}}"#),
            ("web/pnpm-lock.yaml", ""),
            ("api/package.json", r#"{"scripts":{"start":"node index.js"},"dependencies":{"express":"4"}}"#),
            ("lib/package.json", r#"{"scripts":{"build":"tsc"}}"#),
        ]);
        assert_eq!(
            summary(&dir),
            vec![
                ("api".into(), "Express".into(), "cd api && npm install && npm start".into()),
                ("web".into(), "Next.js".into(), "cd web && pnpm install && pnpm dev".into()),
            ]
        );
    }

    #[test]
    fn python_stacks() {
        let dir = project(&[
            ("dj/manage.py", ""),
            ("fa/main.py", "from fastapi import FastAPI\napp = FastAPI()"),
            ("fl/app.py", "from flask import Flask"),
            ("fl/requirements.txt", "Flask==3"),
            ("fl/.venv/bin/python", ""),
        ]);
        assert_eq!(
            summary(&dir),
            vec![
                ("dj".into(), "Django".into(), "cd dj && python3 manage.py runserver".into()),
                ("fa".into(), "FastAPI".into(), "cd fa && python3 -m uvicorn main:app --reload".into()),
                ("fl".into(), "Flask".into(), "cd fl && .venv/bin/python -m flask --app app run --debug".into()),
            ]
        );
    }

    #[test]
    fn fallbacks() {
        let dir = project(&[("static/index.html", "<h1>hi</h1>"), ("tool/Makefile", "build:\n\tcc x.c\nrun:\n\t./a.out\n"), ("go/go.mod", "module x"), ("go/main.go", "")]);
        assert_eq!(
            summary(&dir),
            vec![
                ("go".into(), "Go".into(), "cd go && go run .".into()),
                ("static".into(), "Static site".into(), "cd static && python3 -m http.server 8000".into()),
                ("tool".into(), "Make".into(), "cd tool && make run".into()),
            ]
        );
    }

    #[test]
    fn dependency_lines() {
        assert!(has_dep_line("[dependencies]\naxum = \"0.7\"", "axum"));
        assert!(has_dep_line("axum.workspace = true", "axum"));
        assert!(!has_dep_line("axum-extra = \"1\"", "axum"));
    }
}
