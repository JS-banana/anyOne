use std::{fs, os::unix::fs::PermissionsExt, path::Path};

pub fn install(dir: &Path) {
    let git = dir.join("git");
    fs::write(&git, r#"#!/bin/sh
[ "$1" = --no-optional-locks ] && [ "$GIT_TERMINAL_PROMPT" = 0 ] && [ "$GIT_OPTIONAL_LOCKS" = 0 ] || exit 1
if read -r input; then exit 1; fi
cd "${0%/*}" || exit 1
echo $$ > leader.pid
/bin/sleep 5 &
echo $! > child.pid
( echo started > started; /bin/sleep 2.3; echo leaked > leaked ) &
wait
"#).unwrap();
    fs::set_permissions(git, fs::Permissions::from_mode(0o700)).unwrap();
}
