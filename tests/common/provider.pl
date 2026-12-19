#!/usr/bin/perl
use strict;
use warnings;
use JSON::PP;
use File::Basename qw(basename);

die if exists $ENV{TEST_SECRET};
die unless $ENV{AUTOPILOT_ROLE} eq "executor";

my $codex = basename($0) eq "codex";
if ($^O eq "darwin" && !$codex) {
    die unless ($ENV{USER} // '') eq "autopilot-fixture";
} else {
    die if exists $ENV{USER};
}
if ($ARGV[-1] eq "--help") {
    print $codex ? "exec resume SESSION_ID --json --output-schema" : "--print --resume --output-format stream-json --verbose --json-schema";
    exit;
}
