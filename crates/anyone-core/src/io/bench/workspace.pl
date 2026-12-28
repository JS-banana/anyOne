#!/usr/bin/perl
# Synthetic agents for the workspace benchmarks. No vendor executable is run.
use strict;
use warnings;
use Cwd qw(abs_path getcwd);
use File::Basename qw(basename dirname);
use File::Path qw(make_path);
use JSON::PP qw(encode_json);
use POSIX qw(strftime);
use Time::HiRes qw(clock_gettime CLOCK_MONOTONIC sleep time);

my $kind = basename($0);
my $home = abs_path(dirname($0) . '/..');
my $id = $ENV{ANYONE_SESSION_ID} // '';
die 'expected the private fixture HOME' unless
    $home =~ m{\A/private/tmp/at\.[^/]+\z} && $ENV{HOME} eq $home &&
    getcwd() eq "$home/project" && $id =~ /\A[[:xdigit:]-]{36}\z/ &&
    !grep { exists $ENV{$_} } qw(CLAUDE_CONFIG_DIR CODEX_HOME PI_CODING_AGENT_DIR);

sub write_all {
    my ($handle, $bytes) = @_;
    my $offset = 0;
    while ($offset < length($bytes)) {
        my $n = syswrite($handle, $bytes, length($bytes) - $offset, $offset);
        $n or die "write: $!";
        $offset += $n;
    }
}

sub record {
    my ($handle, $row) = @_;
    write_all($handle, encode_json($row) . "\n");
}

sub open_append {
    my ($path) = @_;
    make_path(dirname($path));
    open my $handle, '>>:raw', $path or die "open fixture output: $!";
    return $handle;
}

my $transcript;
if ($kind eq 'claude') {
    $transcript = open_append("$home/.claude/projects/bench/$id.jsonl");
} elsif ($kind eq 'codex') {
    $transcript = open_append("$home/.codex/sessions/2026/12/06/rollout-bench-$id.jsonl");
    record($transcript, { type => 'session_meta', payload => { id => $id, cwd => getcwd() } });
    record($transcript, { type => 'turn_context', payload => { model => 'bench-codex' } });
} elsif ($kind eq 'agy') {
    # Keep the conversation descriptor open for the real libproc vendor probe.
    our $conversation = open_append("$home/.gemini/antigravity-cli/conversations/$id.db");
    $transcript = open_append("$home/.gemini/antigravity-cli/brain/$id/.system_generated/logs/transcript.jsonl");
    record($transcript, { type => 'USER_INPUT', cwd => getcwd(), step_index => 0, content => 'Benchmark fixture' });
} elsif ($kind eq 'pi') {
    $transcript = open_append("$home/.pi/agent/sessions/--bench--/2026-12-06_$id.jsonl");
} elsif ($kind ne 'shell') {
    die "unknown fixture kind $kind";
}

sub status {
    my ($state) = @_;
    # Cancel a partially replayed escape sequence at a stream boundary.
    write_all(\*STDOUT, "\x18\e\\\e]7501;state=$state:app=$kind\a");
}

my $rows = 0;
sub append_usage {
    my $stamp = strftime('%Y-%m-%dT%H:%M:%SZ', gmtime(time()));
    ++$rows;
    my $row;
    if ($kind eq 'claude') {
        $row = { type => 'assistant', timestamp => $stamp, message => {
            id => "bench-$rows", model => 'bench-claude',
            usage => { input_tokens => 100, output_tokens => 1 },
            content => [{ type => 'text', text => 'Benchmark response' }],
        } };
    } elsif ($kind eq 'codex') {
        $row = { type => 'event_msg', timestamp => $stamp, payload => {
            type => 'token_count', info => {
                last_token_usage => { input_tokens => 100, output_tokens => 1 },
                total_token_usage => { input_tokens => 100 * $rows, output_tokens => $rows },
            },
        } };
    } elsif ($kind eq 'agy') {
        $row = { type => 'PLANNER_RESPONSE', step_index => $rows, status => 'DONE',
            created_at => $stamp, model => 'bench-agy', input_tokens => 100, output_tokens => 1,
            content => 'Benchmark response',
        };
    } else {
        $row = { type => 'message', timestamp => $stamp, message => {
            role => 'assistant', model => 'bench-pi', durationMs => 900,
            usage => { input => 100, output => 1, cacheRead => 0, cacheWrite => 0 },
            content => [{ type => 'text', text => 'Benchmark response' }],
        } };
    }
    record($transcript, $row);
}

sub tap {
    return unless $kind eq 'claude' || $kind eq 'agy';
    my $path = "$home/run/tap/$id.json";
    open my $file, '>:raw', "$path.tmp" or die "open fixture tap: $!";
    chmod 0600, "$path.tmp" or die "chmod fixture tap: $!";
    record($file, { v => 1, kind => $kind, at_ms => int(time() * 1000), session_id => $id,
        model => $kind eq 'claude' ? { id => 'bench-claude' } : 'bench-agy',
        effort => 'high',
    });
    close $file or die "close fixture tap: $!";
    rename "$path.tmp", $path or die "publish fixture tap: $!";
}

system('/bin/stty', 'raw', '-echo') == 0 or die 'stty failed';
append_usage() if $transcript;
status('idle');
write_all(\*STDOUT, "\e]2;workspace-bench-ready\a");

my $input = '';
my ($start, $duration, $slot_index, $mode);
until (defined $start) {
    my $n = sysread(STDIN, my $bytes, 4096);
    die "read benchmark gate: $!" unless defined $n;
    exit 0 unless $n;
    $input .= $bytes;
    ($start, $duration, $slot_index, $mode) =
        $input =~ /\x1fworkspace-bench:(\d+\.\d+):(\d+):([0-7]):(stream|soak|window)\n/;
}

# The window benchmark measures idle, streaming and full scrollback in the
# same signed App. Eight of the fifteen PTYs stay quiet until the last phase.
if ($mode eq 'window') {
    # Queueing input doesn't guarantee delivery before the client detaches.
    open my $primed, '>', "$home/primed-$id" or die "report gate: $!";
    close $primed or die "finish gate: $!";
}
sub fill_window_history {
    my $wait = $start + $duration + 5 - clock_gettime(CLOCK_MONOTONIC);
    sleep($wait) if $wait > 0;
    write_all(\*STDOUT, "\x18\e\\\ec"); # Leave any recorded alternate screen.
    my $rows = ("scrollback " . ("x" x 87) . "\r\n") x 400;
    write_all(\*STDOUT, $rows) for 1 .. 32;
    open my $filled, '>', "$home/filled-$id" or die "report fill: $!";
    close $filled or die "finish fill: $!";
    1 while sysread(STDIN, my $discard, 4096);
    exit 0;
}
fill_window_history() if $mode eq 'window' && $slot_index == 7;

my $log = $slot_index == 6;
my $period = $log ? .002 : .016;
my $chunk = $log ? 40_000 : 1024;
open my $fixture, '<:raw', "$home/replay-$slot_index" or die "open replay: $!";
my $payload = do { local $/; <$fixture> };
close $fixture;
# Replay the original terminal workload with our own turn boundaries.
# Keep capability queries, replacing only recorded status reports.
$payload =~ s/\e\]7501;state=.*?(?:\a|\e\\)//gs;
die 'fixture shorter than its chunk' if length($payload) < $chunk;

sub now { clock_gettime(CLOCK_MONOTONIC) }
my $stdin = '';
vec($stdin, fileno(STDIN), 1) = 1;
sub drain {
    while (select(my $ready = $stdin, undef, undef, 0) > 0) {
        sysread(STDIN, my $discard, 4096) or die "read PTY replies: $!";
    }
}

my ($slot, $sent, $offset, $working) = (0, 0, 0, 0);
my $next_line = $start + .23 + .09 * $slot_index;
my @written;
my $child;
my $end = $start + $duration;
my $delay = $start - now();
sleep($delay) if $delay > 0;
if ($slot_index == 1) {
    $child = fork();
    die "fork fixture subcall: $!" unless defined $child;
    if (!$child) {
        open STDIN, '<', '/dev/null' or die "close subcall stdin: $!";
        exec "$home/subcall/codex", 'exec', '-m', 'gpt-bench-subcall', 'fixture';
        die "exec fixture subcall: $!";
    }
}
while (now() < $end) {
    my $due = $start + $slot * $period;
    last if $due >= $end;
    my $delay = $due - now();
    sleep($delay) if $delay > 0;
    last if now() >= $end;

    # Soak: 4 seconds of PTY output every 20 seconds, while transcripts
    # continue during the quiet portions. Each burst retains the same rates.
    my $active = $mode ne 'soak' || ($slot * ($log ? 2 : 16)) % 20_000 < 4_000;
    if (!$log && $active != $working) {
        status($active ? 'working' : 'idle');
        $working = $active;
    }
    if (!$log && now() >= $next_line) {
        append_usage();
        push @written, [$rows, now()] if $mode eq 'stream';
        tap();
        $next_line += .65 + .13 * (($rows * 3 + $slot_index) % 7);
    }
    if ($active) {
        my $data = substr($payload, $offset, $chunk);
        $data .= substr($payload, 0, $chunk - length($data)) if length($data) < $chunk;
        write_all(\*STDOUT, $data);
        $sent += length($data);
        $offset = ($offset + length($data)) % length($payload);
        drain();
    }
    ++$slot;
}
status('idle') unless $log;
write_all(\*STDOUT, "\x18\e\\\e]2;workspace-bench-done\a");
waitpid($child, 0) if defined $child;
open my $out, '>:raw', "$home/result-$id.tmp" or die "open fixture results: $!";
printf {$out} "%d %d\n", $sent, $rows;
printf {$out} "%d %.9f\n", @$_ for @written;
close $out or die "close fixture results: $!";
rename "$home/result-$id.tmp", "$home/result-$id" or die "publish fixture results: $!";
# Leave the sessions alive for the footprint sample and normal daemon teardown.
fill_window_history() if $mode eq 'window';
1 while sysread(STDIN, my $discard, 4096);
