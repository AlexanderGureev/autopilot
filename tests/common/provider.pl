#!/usr/bin/perl
use strict;
use warnings;
use JSON::PP;
use File::Basename qw(basename);

die if exists $ENV{TEST_SECRET};
die unless $ENV{AUTOPILOT_ROLE} eq "executor";

my $codex = basename($0) eq "codex";
if ($^O eq "darwin" && basename($0) eq "claude") {
    die unless ($ENV{USER} // '') eq "autopilot-fixture";
} else {
    die if exists $ENV{USER};
}
if ($ARGV[-1] eq "--help") {
    if (basename($0) eq "agy") {
        die unless @ARGV == 1;
        print <<'HELP';
  --no-server
  --input-format    Input format (text, stream-json). Requires --output-format stream-json
  --output-format   Output format (text, json, stream-json)
  --json-schema     Schema for stream-json
  --model
  --effort
  --conversation
HELP
    } elsif ($codex) {
        die unless join(" ", @ARGV) =~ /^exec (resume )?--help$/;
        print $ARGV[1] eq "resume" ? "Usage: codex exec resume [SESSION_ID]\n" :
            "Commands:\n  resume   Continue a session\nOptions:\n      --json\n      --output-schema <FILE>\n";
        print "  -m, --model <MODEL>\n  -c, --config <key=value>\n";
    } else {
        die unless @ARGV == 1;
        print "  -p, --print\n  --resume [id]\n  --output-format <format> (stream-json)\n  --verbose\n  --json-schema <schema>\n  --model <model>\n  --effort <level>\n";
    }
    exit;
}
