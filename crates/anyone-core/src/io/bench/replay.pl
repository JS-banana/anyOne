# Test-only PTY producer. Keep load generation outside RUSAGE_SELF.
use strict;
use warnings;
use Time::HiRes qw(clock_gettime CLOCK_MONOTONIC sleep);

my ($path, $fill, $chunk, $ms, $duration, $hold) = @ARGV;
my $period = $ms / 1000;
open my $fixture, '<:raw', $path or die "open fixture: $!";
my $payload = do { local $/; <$fixture> };
close $fixture;
length($payload) or die "empty fixture";
system('/bin/stty', 'raw', '-echo') == 0 or die 'stty failed';

sub now { clock_gettime(CLOCK_MONOTONIC) }

sub emit {
    my ($bytes) = @_;
    my $offset = 0;
    while ($offset < length($bytes)) {
        my $n = syswrite STDOUT, $bytes, length($bytes) - $offset, $offset;
        $n or die "write PTY: $!";
        $offset += $n;
    }
}

my $stdin = '';
vec($stdin, fileno(STDIN), 1) = 1;
sub drain_replies {
    while (select(my $ready = $stdin, undef, undef, 0) > 0) {
        sysread(STDIN, my $discard, 4096) or die "read PTY replies: $!";
    }
}

for (1 .. $fill) {
    emit($payload);
    drain_replies();
}
emit("\e]2;bench-ready\a");

# The parent sends this record only after it sees the ready title. Any
# preceding bytes on stdin are terminal replies, not benchmark commands.
my $input = '';
my $start;
until ($start) {
    sysread(STDIN, my $bytes, 4096) or die "read PTY start: $!";
    $input .= $bytes;
    ($start) = $input =~ /\x1fbench-start:(\d+\.\d+)\n/;
}

# Pace against absolute slots to avoid sleep drift. Short delays can catch
# up, but do not start any more writes after the common end of the window.
my $end = $start + $duration;
my $sent = 0;
my $offset = 0;
for (my $slot = 0; ; ++$slot) {
    my $due = $start + $slot * $period;
    last if $due >= $end;
    my $delay = $due - now();
    sleep($delay) if $delay > 0;
    last if now() >= $end;
    my $data = substr($payload, $offset, $chunk);
    $data .= substr($payload, 0, $chunk - length($data)) if length($data) < $chunk;
    emit($data);
    $sent += length($data);
    $offset = ($offset + length($data)) % length($payload);
    drain_replies();
}
my $remaining = $end - now();
sleep($remaining) if $remaining > 0;
# Cancel a partial control sequence before publishing the payload count.
if ($hold) {
    emit("\x18\e\\\e]2;bench-idle-bytes:$sent\a");
    1 while sysread(STDIN, my $discard, 4096);
} else {
    emit("\x18\e\\\e]2;bench-bytes:$sent\a");
}
