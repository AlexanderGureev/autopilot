#!/usr/bin/perl
use strict;
use warnings;
use JSON::PP;
use Cwd qw(getcwd);
use Digest::SHA qw(sha256_hex);
alarm 300;
$| = 1;
die if exists $ENV{TEST_SECRET} || $ENV{AUTOPILOT_ROLE} ne "executor";

sub read_file {
    open my $f, "<", $_[0] or die $_[0];
    return do { local $/; <$f> };
}
sub mark {
    open my $f, ">>", $_[0] or die $_[0];
    print $f "$_[1]\n";
    close $f or die;
}
sub gate { until (-e $_[0]) {select undef,undef,undef,.01} }
my $mode = -f "mode" ? read_file("mode") : "";
my $command = $ARGV[0];
mark("invoked",join(" ",@ARGV));
if ($ARGV[-1] eq "--help") {
    if (join(" ",@ARGV) eq "run --help") {
        print <<'HELP';
  --session, -s string      Session ID
  --model, -m string        Model to use
  --format choice           Output format (choices: default, json)
  --server string           Server URL
HELP
    } elsif (join(" ",@ARGV) eq "serve --help") {
        print "  --hostname string\n  --port integer\n  --stdio\n";
    } elsif (join(" ",@ARGV) eq "session export --help") {
        print "session export [<session>]\n  --server string\n";
    } else { die }
    exit;
}

my $password = $ENV{OPENCODE_PASSWORD} // die;
die if $password eq "never-record-901487" || $password eq "" || grep {index($_,$password)>=0} @ARGV;
my $call = {argv=>\@ARGV, digest=>sha256_hex($password), pid=>$$, group=>getpgrp(), dir=>getcwd()};
print STDERR "hidden-stderr $password\n";
if ($command eq "serve") {
    my $url = "http://127.0.0.1:".(10000 + $$ % 50000);
    $url = read_file("url") if -f "url";
    mark("serve.calls",encode_json({%$call,url=>$url}));
    exit 17 if $mode eq "serverError";
    print encode_json({url=>$url}),"\n";
    print "hidden-server-output\n";
    if ($mode eq "lostDescendant") {
        gate("export.calls");
        my $parent = $$;
        my $pid = fork();
        die unless defined $pid;
        exit if $pid;
        until (getppid() != $parent) {select undef,undef,undef,.01}
        mark("server-gone",$$);
        # Keep stdout until the client group has stopped.
        alarm 300;
        my $group = decode_json(read_file("export.calls"))->{group};
        while (kill 0, -$group) {select undef,undef,undef,.01}
        exit;
    }
    $SIG{TERM} = "IGNORE" if $mode eq "stubborn";
    die if defined <STDIN>;
    mark("eof",$$);
    gate("release-server") if -e "hold-server";
    mark("exited",$$);
    exit;
}
my $id = "ses_ask";
if ($command eq "session") {
    mark("export.calls", encode_json($call));
    sleep 300 if $mode eq "hangExport";
    if ($mode eq "stuckExport") {
        # The refused reader closes the pipe, but this writer never looks.
        print "{]" . (" " x 65536);
        sleep 300;
    }
    gate("server-gone") if $mode eq "lostDescendant";
    my @turns = map {decode_json($_)->{task}} split /\n/, read_file("ask.calls");
    pop @turns if $mode eq "stale";
    my @messages;
    for my $task (@turns) {
        push @messages, {type=>"user",text=>JSON::PP->new->encode($task)},
            {type=>"assistant",text=>"hidden-transcript"}, {type=>"idle",outcome=>"succeeded"};
    }
    if ($mode eq "otherNode") {
        $turns[-1]->{request}{nodeId} = "different";
        push @messages, {type=>"user",text=>JSON::PP->new->encode($turns[-1])},
            {type=>"assistant"}, {type=>"idle",outcome=>"succeeded"};
    }
    if ($mode eq "unanswered") { splice @messages,-2,1; }
    if ($mode eq "open") { pop @messages; }
    if ($mode eq "failed" || $mode eq "interrupted") {
        $messages[-1]->{outcome} = $mode;
        push @messages, {type=>"idle",outcome=>"succeeded"} if $mode eq "interrupted";
    }
    $messages[-1]->{error} = "hidden-error" if $mode eq "idleError";
    @messages = () if $mode eq "empty";
    $id = "ses_other" if $mode eq "otherId";
    my $dir = $mode eq "otherDir" ? $ENV{HOME} : getcwd();
    my $info = {id=>$id,location=>{directory=>$dir}};
    $info = [$id,[$dir]] if $mode eq "asInfo";
    $messages[-3] = ["user",$messages[-3]->{text},undef,undef] if $mode eq "asUser";
    $messages[-2] = ["assistant",undef,undef,undef] if $mode eq "asAssistant";
    $messages[-1] = ["idle",undef,"succeeded",undef] if $mode eq "asIdle";
    print encode_json({info=>$info,messages=>\@messages});
    print "{}" if $mode eq "twoExports";
    exit($mode eq "exportError" ? 18 : 0);
}

die unless $command eq "run";
my $input = do {local $/; <STDIN>};
my $task = decode_json($input);
my $q = $task->{request};
die unless $q->{version} == 1 && $q->{workspace} eq getcwd() && index($input,$password)<0;
my $node = $q->{nodeId};
$id = "ses_$node";
mark("$node.calls", encode_json({%$call,task=>$task}));
sleep 300 if $mode eq "hangRun" || $mode eq "stubborn";
$id = "ses_other" if $mode eq "changed";
my $message = "old";
sub emit {
    my ($kind, %fields) = @_;
    print encode_json({type=>$kind,sessionID=>$id,part=>{sessionID=>$id,messageID=>$message,%fields}}),"\n";
}
sub tool {
    my ($index,$name,$status) = @_;
    emit("tool_use",id=>"$index",tool=>$name,state=>{status=>$status,input=>"hidden-tool",output=>"hidden-output",error=>"hidden-error"});
}
my $ok = {status=>"completed",message=>"ok",outputs=>{}};
my $json = JSON::PP->new->canonical;
my $raw = $json->encode({response=>$ok});
if ($node eq "ask" && (!exists($q->{answer}) || $mode eq "askAgain")) {
    $raw = $json->encode({response=>{status=>"blocked",message=>"Which version?"}});
} elsif ($node eq "ask") {
    $raw = $json->encode({response=>{status=>"completed",message=>"ready in full",outputs=>{text=>"hidden-port".("x" x 40000)}}});
}
emit("step_start");
emit("text",text=>$json->encode({response=>{status=>"completed",message=>"hidden-old",outputs=>{}}}));
tool(2,"read_file","running");
gate("send-result") if $mode eq "observe";
tool(4,"read_file","running");
tool(4,"read_file","error");
tool(2,"read_file","completed");
tool(3,"write_file","error");
emit("step_finish",reason=>"tool-calls");
$message = "final";
if ($node eq "reusedStep") {
    $message = "middle";
    emit("step_start");
    $message = "old";
}
emit("step_start");
emit("reasoning",text=>"hidden-reasoning");
emit("retry",text=>"hidden-retry");
emit("text",messageID=>"old",text=>"hidden-late") unless $node eq "reusedStep";
$raw = read_file("$node.reply") if -f "$node.reply";
$raw .= $raw if $node eq "twice";
$raw = "hidden-prefix $raw" if $node eq "prose";
chop $raw if $node eq "truncated";
tool(8,"write_file","completed") if $node eq "tool";
if ($node ne "noText") {
    my $offset = $node eq "ask" && $raw =~ /ready in full/ ? index($raw,"in full") : 5;
    if ($mode eq "splitLeak" || $node eq "splitLeak") {
        $raw =~ s/"message":"[^"]*"/"message":"$password"/ or die;
        $offset = index($raw,$password) + 32;
    }
    emit("text",text=>substr($raw,0,$offset));
    emit("step_finish",reason=>($node eq "length" ? "length" : "stop")) unless $node eq "noFinish";
    emit("step_finish",reason=>"stop") if $node eq "duplicate";
    emit("text",text=>substr($raw,$offset));
}
emit("text",text=>"",sessionID=>"ses_other") if $node eq "wrongPart";
emit("text",text=>"",messageID=>" ") if $node eq "emptyId";
emit("error",error=>"hidden-failure") if $node eq "error";
print "hidden-broken\n" if $node eq "broken";
emit("retry",text=>$password) if $node eq "leak";
if ($node eq "foreign") { $id = "other"; emit("retry"); }
gate("finish-agent") if $mode eq "observe";
exit 23 if $node eq "exit" || $mode eq "rejected";
