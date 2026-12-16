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
    print $codex ? "exec resume SESSION_ID --json --output-schema" : "--print --resume --output-format --json-schema";
    exit;
}

open(my $probe,"-|","autopilot","answer","Q1","--approve","--json") or die;
my $denied=decode_json(do {local $/; <$probe>});
close $probe;
die unless ($? >> 8)==2 && $denied->{error}->{message}=~/executor/;

my $input = decode_json(do {local $/; <STDIN>});
my $q = $input->{request};
die unless $input->{assignment} && $q->{version} == 1;
my $node = $q->{nodeId};
my $id = "session-$node-1";
my $answer = exists $q->{answer};
my $schema;
if ($codex) {
    die unless join(" ",@ARGV[0..2]) eq "exec --json --output-schema";
    open(my $file,"<",$ARGV[3]) or die;
    $schema = decode_json(do {local $/; <$file>});
    die unless join(" ", @ARGV[4..$#ARGV]) eq ($answer ? "resume $id -" : "-");
} else {
    die unless join(" ",@ARGV[0..3]) eq "-p --output-format json --json-schema";
    $schema = decode_json($ARGV[4]);
    die unless join(" ", @ARGV[5..$#ARGV]) eq ($answer ? "--resume $id" : "");
}
die unless $schema->{properties}->{response};

if ($answer) {
    die unless $q->{answer} eq "$node\nline 2\n" && $q->{requestId} && !exists $q->{repair};
}

my $reply = {response => $answer ? {status=>"completed",message=>"ok",outputs=>{}} :
    {status=>"blocked",message=>"question from $node"}};
if ($codex) {
    print encode_json($_),"\n" for ({type=>"thread.started",thread_id=>$id},
        {type=>"item.completed",item=>{type=>"command_execution",text=>"ignore"}},
        {type=>"item.completed",item=>{type=>"agent_message",text=>encode_json($reply)}},
        {type=>"turn.completed"});
} else {
    print encode_json({type=>"result",session_id=>$id,structured_output=>$reply,is_error=>JSON::PP::false,result=>"ignore"});
}
