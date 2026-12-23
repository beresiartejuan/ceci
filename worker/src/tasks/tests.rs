use std::time::Instant;

use ceci_protocol::TaskKind;
use tokio::sync::oneshot;

use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ceci-tasks-{name}-{}", crate::chats::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tasks(name: &str) -> (Tasks, PathBuf, broadcast::Receiver<WorkerEvent>) {
    let dir = temp_dir(name);
    let (tx, rx) = broadcast::channel(256);
    (Tasks::with_dir(dir.join("tasks"), tx).unwrap(), dir, rx)
}

fn launch(script: &str, cwd: &Path, output: OutputFormat) -> Launch {
    Launch {
        task: Task {
            kind: if output == OutputFormat::PiJson { TaskKind::Pi } else { TaskKind::Command },
            title: "prueba".into(),
            input: script.into(),
            cwd: cwd.display().to_string(),
            timeout_minutes: 1,
            ..Task::default()
        },
        argv: vec!["sh".into(), "-c".into(), script.into()],
        env: vec![("CECI_TEST_VAR".into(), "valor".into())],
        cwd: cwd.to_path_buf(),
        output,
    }
}

/// Lanza y espera a que termine.
async fn run_to_end(t: &Tasks, l: Launch, timeout: Duration) -> Task {
    let (tx, rx) = oneshot::channel();
    let started = t.spawn_with_timeout(l, timeout, move |task| tx.send(task).unwrap()).unwrap();
    assert_eq!(started.state, TaskState::Running);
    let done = tokio::time::timeout(Duration::from_secs(20), rx).await.expect("no terminó").unwrap();
    assert_eq!(done.id, started.id);
    done
}

fn log_of(t: &Tasks, id: &str) -> String {
    t.detail(id, usize::MAX).unwrap().log
}

#[tokio::test]
async fn plain_command_fails_with_exit_code() {
    let (t, dir, mut events) = tasks("plain");
    let script = "echo hola; echo error >&2; echo \"var=$CECI_TEST_VAR term=$TERM\"; exit 3";
    let task = run_to_end(&t, launch(script, &dir, OutputFormat::Plain), Duration::from_secs(10)).await;
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(task.exit_code, Some(3));
    assert_eq!(task.error.as_deref(), Some("terminó con código 3"));
    assert!(task.finished_at.is_some());
    let log = log_of(&t, &task.id);
    assert!(log.contains("hola\n") && log.contains("error\n") && log.contains("var=valor term=dumb"), "{log}");
    assert_eq!(task.log_bytes, log.len() as u64);
    let summary = task.summary.unwrap();
    assert!(summary.contains("hola") && summary.contains("var=valor"));
    assert!(task.changes.is_none(), "la carpeta temporal no es un repo");
    // Persistido y avisado.
    assert_eq!(t.get(&task.id).unwrap().state, TaskState::Failed);
    assert_eq!(t.running(), 0);
    let mut seen = 0;
    while let Ok(ev) = events.try_recv() {
        if let WorkerEvent::TasksChanged { id: Some(id) } = ev {
            assert_eq!(id, task.id);
            seen += 1;
        }
    }
    assert!(seen >= 2, "al empezar y al terminar");
    let (tx, _) = broadcast::channel(4);
    let again = Tasks::with_dir(dir.join("tasks"), tx).unwrap();
    assert_eq!(again.get(&task.id).unwrap().exit_code, Some(3));
}

#[tokio::test]
async fn plain_command_done() {
    let (t, dir, _) = tasks("done");
    let task = run_to_end(&t, launch("seq 1 100", &dir, OutputFormat::Plain), Duration::from_secs(10)).await;
    assert_eq!(task.state, TaskState::Done);
    assert_eq!(task.exit_code, Some(0));
    assert!(task.error.is_none());
    let summary = task.summary.unwrap();
    assert!(summary.starts_with("71\n") && summary.ends_with("\n100"), "{summary}");
}

const PI_EVENTS: &[&str] = &[
    r#"{"type":"session","id":"abc"}"#,
    r#"{"type":"agent_start"}"#,
    r#"{"type":"tool_execution_start","toolCallId":"1","toolName":"bash","args":{"command":"ls -la"}}"#,
    r#"{"type":"tool_execution_end","toolCallId":"1","toolName":"bash","result":{"content":[{"type":"text","text":"a.txt\nb.txt"}]},"isError":false}"#,
    r#"{"type":"tool_execution_start","toolCallId":"2","toolName":"read","args":{"path":"/x/no.txt"}}"#,
    r#"{"type":"tool_execution_end","toolCallId":"2","toolName":"read","result":{"content":[{"type":"text","text":"ENOENT"}]},"isError":true}"#,
    r#"{"type":"message_update","message":{"role":"assistant","usage":{"cost":{"total":0.01}}},"assistantMessageEvent":{"type":"text_delta","delta":"Lis"}}"#,
    r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"Listo: hay dos archivos."}],"usage":{"cost":{"total":0.02}},"stopReason":"stop"}}"#,
    r#"{"type":"message_end","message":{"role":"user","content":"no se muestra"}}"#,
    r#"{"type":"agent_settled","aborted":false}"#,
];

fn fake_pi(events: &[&str]) -> String {
    let quoted: Vec<String> = events.iter().map(|e| format!("'{e}'")).collect();
    format!("printf '%s\\n' {}; echo 'aviso de pi' >&2", quoted.join(" "))
}

#[tokio::test]
async fn pi_events_become_a_readable_log() {
    let (t, dir, _) = tasks("pi");
    let task = run_to_end(&t, launch(&fake_pi(PI_EVENTS), &dir, OutputFormat::PiJson), Duration::from_secs(10)).await;
    assert_eq!(task.state, TaskState::Done, "{:?}", task.error);
    assert_eq!(task.steps, 2);
    assert_eq!(task.summary.as_deref(), Some("Listo: hay dos archivos."));
    assert!((task.cost_usd.unwrap() - 0.02).abs() < 1e-9);
    let log = log_of(&t, &task.id);
    let expected = "▶ bash: ls -la\n    a.txt\n    b.txt\n▶ read: /x/no.txt\n  ✗ ENOENT\n💬 Listo: hay dos archivos.\n";
    assert!(log.contains(expected), "{log}");
    assert!(log.contains("[stderr] aviso de pi"));
    assert!(!log.contains("no se muestra") && !log.contains("session"));
}

#[tokio::test]
async fn pi_unrecovered_error_fails() {
    let (t, dir, _) = tasks("pierr");
    let events = [
        r#"{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"401 clave inválida"}}"#,
    ];
    let task = run_to_end(&t, launch(&fake_pi(&events), &dir, OutputFormat::PiJson), Duration::from_secs(10)).await;
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(task.exit_code, Some(0));
    assert_eq!(task.error.as_deref(), Some("401 clave inválida"));
}

#[tokio::test]
async fn timeout_kills_the_group() {
    let (t, dir, _) = tasks("timeout");
    let start = Instant::now();
    let task = run_to_end(
        &t,
        launch("echo empieza; sleep 30 & sleep 30; wait", &dir, OutputFormat::Plain),
        Duration::from_millis(300),
    )
    .await;
    assert_eq!(task.state, TaskState::TimedOut);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(task.error.unwrap().contains("tiempo límite"));
    let log = log_of(&t, &task.id);
    assert!(log.starts_with("empieza\n") && log.contains("[ceci] se pasó del tiempo límite"), "{log}");
}

#[tokio::test]
#[ignore = "tarda ~5 s: espera la gracia entre SIGTERM y SIGKILL"]
async fn sigterm_ignored_then_sigkill() {
    let (t, dir, _) = tasks("sigkill");
    let start = Instant::now();
    let script = "trap '' TERM; sleep 30";
    let task = run_to_end(&t, launch(script, &dir, OutputFormat::Plain), Duration::from_millis(200)).await;
    assert_eq!(task.state, TaskState::TimedOut);
    // El SIGTERM ignorado se hereda a sleep: lo corta el SIGKILL después de la gracia.
    assert!(start.elapsed() < Duration::from_secs(8));
}

#[tokio::test]
async fn cancel_stops_it() {
    let (t, dir, _) = tasks("cancel");
    let (tx, rx) = oneshot::channel();
    let task = t
        .spawn_with_timeout(launch("sleep 30", &dir, OutputFormat::Plain), Duration::from_secs(60), move |task| {
            tx.send(task).unwrap()
        })
        .unwrap();
    assert_eq!(t.running(), 1);
    assert!(t.delete(&task.id).is_err(), "no se borra mientras corre");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(t.cancel(&task.id));
    assert!(!t.cancel("no-existe"));
    let done = tokio::time::timeout(Duration::from_secs(10), rx).await.unwrap().unwrap();
    assert_eq!(done.state, TaskState::Cancelled);
    assert_eq!(t.running(), 0);
    assert!(!t.cancel(&task.id));
    let log_path = t.log_path(&task.id);
    assert!(log_path.exists());
    assert!(t.delete(&task.id).unwrap());
    assert!(!log_path.exists());
    assert!(t.get(&task.id).is_none());
    assert!(!t.delete(&task.id).unwrap());
}

#[tokio::test]
async fn spawn_error_leaves_nothing() {
    let (t, dir, _) = tasks("spawnerr");
    let mut l = launch("", &dir, OutputFormat::Plain);
    l.argv = vec!["/no/existe/programa".into()];
    assert!(t.spawn(l, |_| {}).is_err());
    assert!(t.list().is_empty());
    assert_eq!(t.running(), 0);
}

#[test]
fn restart_marks_running_as_interrupted() {
    let dir = temp_dir("restart");
    let running = Task { id: "a".into(), state: TaskState::Running, created_at: 1, ..Task::default() };
    let done = Task { id: "b".into(), state: TaskState::Done, created_at: 2, ..Task::default() };
    std::fs::write(dir.join("tasks.json"), serde_json::to_vec(&vec![running, done]).unwrap()).unwrap();
    let (tx, _) = broadcast::channel(4);
    let t = Tasks::with_dir(dir.clone(), tx).unwrap();
    let a = t.get("a").unwrap();
    assert_eq!(a.state, TaskState::Interrupted);
    assert_eq!(a.error.as_deref(), Some("el worker se reinició mientras corría"));
    assert!(a.finished_at.is_some());
    assert_eq!(t.get("b").unwrap().state, TaskState::Done);
    assert_eq!(t.list().iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
    // Quedó guardado.
    let saved: Vec<Task> = serde_json::from_slice(&std::fs::read(dir.join("tasks.json")).unwrap()).unwrap();
    assert!(saved.iter().all(|t| !t.state.is_running()));
}

#[test]
fn prunes_to_the_newest_finished() {
    let dir = temp_dir("prune");
    let mut records: Vec<Task> = (0..105)
        .map(|i| Task { id: format!("t{i:03}"), state: TaskState::Done, created_at: 1000 + i, ..Task::default() })
        .collect();
    records.push(Task { id: "viva".into(), state: TaskState::Running, created_at: 1, ..Task::default() });
    for t in &records {
        std::fs::write(dir.join(format!("{}.log", t.id)), "x").unwrap();
    }
    std::fs::write(dir.join("tasks.json"), serde_json::to_vec(&records).unwrap()).unwrap();
    let (tx, _) = broadcast::channel(4);
    let t = Tasks::with_dir(dir.clone(), tx).unwrap();
    // La que "corría" pasa a interrumpida y es la más vieja: se va también.
    let list = t.list();
    assert_eq!(list.len(), MAX_FINISHED);
    assert_eq!(list[0].id, "t104");
    assert_eq!(list.last().unwrap().id, "t005");
    for gone in ["viva", "t000", "t004"] {
        assert!(t.get(gone).is_none());
        assert!(!dir.join(format!("{gone}.log")).exists());
    }
    assert!(dir.join("t005.log").exists());
}

#[tokio::test]
async fn detail_tail_starts_at_a_line() {
    let (t, dir, _) = tasks("tail");
    let task = run_to_end(&t, launch("seq 1 1000", &dir, OutputFormat::Plain), Duration::from_secs(10)).await;
    let full = t.detail(&task.id, usize::MAX).unwrap();
    assert!(!full.truncated && full.log.starts_with("1\n2\n"));
    let d = t.detail(&task.id, 50).unwrap();
    assert!(d.truncated && d.log.ends_with("999\n1000\n") && d.log.len() < 50);
    let first = d.log.lines().next().unwrap();
    assert!(full.log.contains(&format!("\n{first}\n")), "empieza en una línea entera: {first:?}");
    assert!(t.detail("no-existe", 10).is_none());
}

#[test]
fn tail_cut_respects_utf8() {
    assert_eq!(cut_tail_start(b"ola\nchau\n"), b"chau\n");
    // Sin salto de línea: saltea los bytes de continuación.
    let s = "ñandú".as_bytes();
    assert_eq!(cut_tail_start(&s[1..]), "andú".as_bytes());
    // El único salto está al final: se queda con la línea sin cortar más.
    assert_eq!(cut_tail_start(b"abc\n"), b"abc\n");
}

#[tokio::test]
async fn git_changes_are_reported() {
    if std::process::Command::new("git").arg("--version").output().is_err() {
        eprintln!("sin git: se saltea");
        return;
    }
    let (t, dir, _) = tasks("git");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "uno\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "inicio"]);
    let script = "echo dos >> a.txt; echo nuevo > b.txt";
    let task = run_to_end(&t, launch(script, &repo, OutputFormat::Plain), Duration::from_secs(10)).await;
    let changes = task.changes.expect("hay cambios");
    assert!(changes.contains(" M a.txt") && changes.contains("?? b.txt"), "{changes}");
    assert!(changes.contains("1 file changed"), "{changes}");
    // Sin cambios: nada.
    let task = run_to_end(&t, launch("true", &dir, OutputFormat::Plain), Duration::from_secs(10)).await;
    assert!(task.changes.is_none());
}
