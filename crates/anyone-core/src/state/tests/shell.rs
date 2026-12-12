//! Real PTY and job control with a local, inert status reporter. No vendor
//! executable or login is required for these tests.
use super::*;

fn launch(f: &Fixture) -> (Client, Uuid, u64) {
    let hydrate = fs::read_to_string(&f.shell).unwrap();
    script(
        &f.shell,
        &format!(
            r#"
if [ "$1" = "-l" ];then
    exec /bin/zsh -f -i
fi
{hydrate}"#
        ),
    );
    let source = f.bin.join("reporter.c");
    fs::write(
        &source,
        r#"
#include <stdio.h>
#include <string.h>
#include <signal.h>
#include <unistd.h>
#include <stdlib.h>
int main(int argc, char** argv) {
    if (argc>1 && !strcmp(argv[1],"exec")) {
        sleep(2);
        return 0;
    }
    setvbuf(stdout,NULL,_IONBF,0);
    const char *app=strstr(argv[0],"claude")?"claude-code":"codex";
    if(argc>1 && !strcmp(argv[1],"wrong")) app="claude-code";
    printf("\033]7501;state=working:app=%s\007",app);
    if (argc>1 && (!strcmp(argv[1],"held") || !strcmp(argv[1],"wrong"))) {
        printf("\033]2;%s\007",argv[2]);
        usleep(800000);
        return 0;
    }
    char input[64];
    while (fgets(input,sizeof(input),stdin)) {
        switch (input[0]) {
        case 'q': return 0;
        case 's': raise(SIGTSTP);printf("\033]7501;state=working:app=%s\007",app);break;
        case 'p': printf("\033]7501;state=blocked:kind=permission:app=%s\007",app);break;
        case 'd': printf("\033]7501;state=done:app=%s\007",app);break;
        case 'w': printf("\033]7501;state=working:app=%s\007",app);break;
        case 'a': system("codex exec child > result");break;
        }
    }
    return 0;
}
"#,
    )
    .unwrap();
    let exe = f.bin.join("codex");
    assert!(
        Process::new("/usr/bin/cc")
            .arg(source)
            .arg("-o")
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    fs::copy(&exe, f.bin.join("claude")).unwrap();
    fs::copy(&exe, f.bin.join("vim")).unwrap();
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let profile = client
        .snapshot(|s| !s.profiles.is_empty())
        .0
        .profiles
        .into_iter()
        .find(|p| p.agent_kind == "shell")
        .unwrap()
        .id;
    let owner = client.launch(&f.project, project, profile);
    let snap = client
        .snapshot(|s| session(s, owner).is_some_and(|s| s.core_id.is_some()))
        .0;
    let id = session(&snap, owner).unwrap().core_id.unwrap();
    (client, owner, id)
}

#[test]
fn foreground_reports_drive_only_a_temporary_identity_and_its_own_calls() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    let io = client.workspace.runtime();
    let send = |line: &[u8]| io.write(id, line).unwrap();
    send(b"codex --model gpt-6.2-sol -c model_reasoning_effort=high\n");
    let active = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_status == Some(Lifecycle::Running)))
        .0;
    let shell = session(&active, owner).unwrap();
    assert_eq!(shell.agent_kind, "shell");
    assert_eq!(shell.lifecycle, Lifecycle::Ready);
    assert_eq!(shell.shell_agent, Some("codex"));
    assert_eq!(shell.observed_model.as_deref(), Some("gpt-6.2-sol"));
    assert_eq!(shell.observed_effort.as_deref(), Some("high"));
    assert_eq!(active.running_count, 1);
    assert!(!active.prevent_sleep && !shell.unread);
    send(b"p\n");
    let blocked = client
        .snapshot(|s| {
            session(s, owner).is_some_and(|r| {
                r.shell_status == Some(Lifecycle::WaitingInput(WaitingKind::Permission))
            })
        })
        .0;
    assert!(!session(&blocked, owner).unwrap().unread);
    send(b"w\na\n");
    let (snapshot, ..) = client.snapshot(|s| {
        s.subcalls
            .iter()
            .any(|c| c.session == owner && c.ended_at_ms == 0)
    });
    assert_eq!(snapshot.subcalls.len(), 1);
    assert_eq!(
        snapshot.subcalls[0].agent_kind,
        crate::agents::AgentKind::Codex
    );
    send(b"d\n");
    client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_status == Some(Lifecycle::Ready)));
    assert!(
        !client
            .queued
            .iter()
            .any(|e| matches!(e, Seen::Notification(..)))
    );
    client.queued.clear();
    send(b"q\n");
    let returned = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent.is_none()))
        .0;
    let shell = session(&returned, owner).unwrap();
    assert_eq!(shell.lifecycle, Lifecycle::Ready);
    assert!(
        shell.shell_status.is_none()
            && shell.observed_model.is_none()
            && shell.observed_effort.is_none()
    );
    assert_eq!(returned.running_count, 0);
    send(b"claude --model sonnet\n");
    let again = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("claude")))
        .0;
    assert_eq!(
        session(&again, owner).unwrap().observed_model.as_deref(),
        Some("sonnet")
    );
    assert!(
        !client
            .queued
            .iter()
            .any(|e| matches!(e, Seen::Notification(..)))
    );
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn a_foreground_group_and_matching_app_are_both_required() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    for (line, title) in [
        ("codex held background &", "background"),
        ("codex held pipeline | /bin/cat", "pipeline"),
        ("codex wrong mismatch", "mismatch"),
        ("vim held unknown", "unknown"),
    ] {
        client
            .workspace
            .runtime()
            .write(id, format!("{line}\n").as_bytes())
            .unwrap();
        let snap = client
            .snapshot(|s| session(s, owner).is_some_and(|r| r.title.as_deref() == Some(title)))
            .0;
        assert!(
            session(&snap, owner).unwrap().shell_agent.is_none(),
            "{title}"
        );
        assert_eq!(snap.running_count, 0);
    }
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn suspension_resume_and_exec_replacement_keep_the_shell_owner() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    let io = client.workspace.runtime();
    let send = |line: &[u8]| io.write(id, line).unwrap();
    let observed = |client: &mut Client, agent: Option<&str>| {
        let snap = client
            .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == agent))
            .0;
        let shell = session(&snap, owner).unwrap();
        assert_eq!(shell.core_id, Some(id));
        assert_eq!(shell.agent_kind, "shell");
        assert!(!shell.unread && !snap.prevent_sleep);
    };
    send(b"codex --model gpt-6.2-sol\n");
    observed(&mut client, Some("codex"));
    client.queued.clear();
    send(b"s\n");
    observed(&mut client, None);
    send(b"fg\n");
    observed(&mut client, Some("codex"));
    client.queued.clear();
    send(b"q\n");
    observed(&mut client, None);
    send(b"exec claude --model sonnet\n");
    observed(&mut client, Some("claude"));
    send(b"q\n");
    let exited = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.lifecycle == Lifecycle::Exited))
        .0;
    assert!(session(&exited, owner).unwrap().shell_agent.is_none());
}

#[test]
fn replay_cannot_relabel_a_shell_until_a_new_matching_report_arrives() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    client
        .workspace
        .runtime()
        .write(id, b"codex --model gpt-6.2-sol\n")
        .unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")));
    let rename = client
        .workspace
        .rename_session(owner, "Manual".into())
        .unwrap();
    client.result(rename).unwrap();
    drop(client);
    let mut client = f.open();
    let ready = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.core_id.is_some()))
        .0;
    let row = session(&ready, owner).unwrap();
    assert_eq!(row.shell_agent, None);
    assert_eq!(row.observed_model, None);
    assert_eq!(row.title.as_deref(), Some("Manual"));
    let core = row.core_id.unwrap();
    client.wait(|event|matches!(event, Seen::ProgramReport{id,state:Some((1,_)),replay:true,..} if *id==core));
    // Even a repeated state is a new live report after a replay.
    client.workspace.runtime().write(core, b"w\n").unwrap();
    let current = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")))
        .0;
    let active = session(&current, owner).unwrap();
    assert_eq!(active.title.as_deref(), Some("Manual"));
    assert!(active.title_is_manual && !active.unread && !current.prevent_sleep);
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn plain_shell_submission_discovers_an_exec_without_an_osc_report() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    client
        .workspace
        .runtime()
        .write(id, b"codex exec direct > one.out\n")
        .unwrap();
    let observed = client
        .snapshot(|s| {
            s.subcalls
                .iter()
                .any(|c| c.session == owner && c.ended_at_ms == 0)
        })
        .0;
    let row = session(&observed, owner).unwrap();
    assert!(row.shell_agent.is_none());
    assert_eq!(row.agent_kind, "shell");
    assert_eq!(observed.subcalls.len(), 1);
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}
