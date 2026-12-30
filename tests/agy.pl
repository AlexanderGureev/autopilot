use Cwd qw(getcwd);

alarm 300;
$| = 1;
my $input = do { local $/; <STDIN> };
die unless $input =~ /^[^\n]+\n\z/;
my $event = decode_json($input);
die unless $event->{event} eq 'user';
my $task = JSON::PP->new->decode($event->{message}{content});
my $q = $task->{request};
die unless $q->{version} == 1 && $q->{workspace} eq getcwd();
my $node = $q->{nodeId};
my $answer = exists $q->{answer};
my $id = "chat-$node";
open my $f, ">>", "$node.calls" or die;
print $f encode_json({argv=>\@ARGV,task=>$task}),"\n";
close $f or die;
if ($node eq "ask" && $answer) {
    until (-e "send-init") { select undef,undef,undef,0.01 }
}

sub emit { print encode_json($_[0]),"\n" }
sub step {
    my ($index, %fields) = @_;
    emit({event=>"step_update",step_update=>{conversation_id=>$id,step_index=>$index,%fields}});
}
$id = "other" if $node eq "changed" && $answer;
$id = "-latest" if $node eq "invalidId";
my $init = {event=>"init",conversation_id=>$id,init=>{json_schema=>"hidden-init"}};
emit($init) unless $node eq "noInit";
emit($init) if $node eq "secondInit";
step(0,conversation_id=>"foreign") if $node eq "wrongStep";
exit if $node eq "cut";
if ($node eq "refused" && !grep { $_ eq "--conversation" } @ARGV) {
    step(0,step_type=>"tool",state=>"ERROR");
    emit({event=>"result",result=>{conversation_id=>$id,status=>"ERROR",error=>"hidden-detail"}});
    exit 19;
}

my $reply = {status=>"completed",message=>"ok",outputs=>{}};
if (!$answer && $node =~ /^(ask|changed|lost|resume)$/) {
    $reply = {status=>"blocked",message=>"Which version?"};
} elsif ($node eq "ask") {
    print STDERR "hidden-stderr\n";
    step(1,step_type=>"agent_response",state=>"ACTIVE",text_delta=>"Checking ");
    step(2,step_type=>"tool",state=>"ACTIVE",tool_name=>"read_file",
        tool_info=>{parameters=>{path=>"hidden-path"}});
    until (-e "send-result") { select undef,undef,undef,0.01 }
    step(4,step_type=>"tool",state=>"ACTIVE",tool_name=>"read_file");
    step(4,step_type=>"tool",state=>"DONE",tool_name=>"read_file",
        tool_info=>{error=>{message=>"file is missing"}});
    step(2,step_type=>"tool",state=>"DONE",
        tool_info=>{output=>"hidden-tool"},subagent_info=>{subagents=>[{conversation_id=>"child"}]});
    step(3,step_type=>"tool",state=>"DONE",
        tool_info=>{name=>"write_file",error=>{message=>"disk is full"}});
    step(1,step_type=>"agent_response",state=>"ACTIVE",text_delta=>"the report\nand ");
    step(1,step_type=>"agent_response",state=>"DONE",text_delta=>"its sources.\n");
    step(6,step_type=>"tool",state=>"ACTIVE",tool_name=>"run_command",
        tool_info=>{parameters=>{CommandLine=>"wc -l report.md"}});
    step(6,step_type=>"tool",state=>"DONE",tool_name=>"run_command",
        tool_info=>{parameters=>{CommandLine=>"wc -l report.md"},output=>"hidden-tool"});
    step(7,step_type=>"agent_response",state=>"DONE");
    step(8,step_type=>"tool",state=>"ACTIVE",tool_name=>"edit_file",
        tool_info=>{parameters=>{Path=>"docs/report.md"}});
    step(8,step_type=>"tool",state=>"ERROR",tool_name=>"edit_file",
        tool_info=>{parameters=>{Path=>"docs/report.md"},error=>{type=>"TOOL_ERROR",message=>"no edits were applied"}});
    # The reply itself also arrives as text before the result.
    step(9,step_type=>"agent_response",state=>"ACTIVE",text_delta=>'{"response":{"status":"completed",');
    step(9,step_type=>"agent_response",state=>"DONE",text_delta=>'"message":"ready in full","outputs":{"text":"hidden-port"}}}');
    step(10,step_type=>"agent_response",state=>"ACTIVE",text_delta=>'{"response":{"message":"hidden-reply'.("x" x 20000));
    step(10,step_type=>"agent_response",state=>"DONE",text_delta=>("x" x 20000).'"}}');
    $reply = {status=>"completed",message=>"ready in full",outputs=>{text=>"hidden-port".("x" x 40000)}};
} elsif ($node eq "lost") {
    step(4,step_type=>"tool",state=>"DONE",tool_name=>"write_file");
} elsif ($node eq "failure") {
    $reply = {status=>"failed",message=>"declined by agent"};
} elsif ($node eq "wrong") {
    $reply->{outputs} = {text=>42};
} elsif ($node eq "deep" || $node eq "deeper") {
    my $value = "end";
    $value = [$value] for 1..($node eq "deep" ? 127 : 128);
    $reply->{outputs} = {seq=>$value};
    $reply->{message} = "a".("\x{42f}" x 16200)."\ninside-record!\n".("\x{42f}" x 3800) if $node eq "deep";
}
my $result = {conversation_id=>$id,status=>"SUCCESS",response=>'{"response":{"status":"completed","message":"hidden-copy","outputs":{}}}',
              json_schema=>"hidden-schema",structured_output=>{response=>$reply}};
if (-e "$node.reply") {
    open my $file, "<", "$node.reply" or die;
    my $raw = do { local $/; <$file> };
    $result->{structured_output} = "RAW";
    my $line = encode_json({event=>"result",result=>$result});
    $line =~ s/"RAW"/$raw/ or die;
    print "$line\n";
    exit;
}
delete $result->{structured_output} if $node eq "text";
if ($node eq "denied") {
    step(6,step_type=>"agent_response",state=>$_,text_delta=>"\x{42f}" x 10000) for "ACTIVE","DONE";
    step(7,step_type=>"tool",state=>"ERROR",tool_name=>"read_file",
        tool_info=>{parameters=>{Path=>"hidden-file"},error=>{type=>"TOOL_ERROR",message=>"outside the workspace"}});
    $result->{denied_actions} = [{action=>"read_file",display_name=>"hidden-name"}];
    delete $result->{structured_output};
}
$result->{conversation_id} = "foreign" if $node eq "wrongResult";
$result->{status} = "ERROR" if $node eq "status" || ($node eq "lost" && $answer);
$result->{error} = "session not found: hidden-error" if $node eq "error" || ($node eq "lost" && $answer);
my $last = {event=>"result",result=>$result};
emit($last);
emit($last) if $node eq "twice";
print "hidden-garbage\n" if $node eq "broken";
step(5,state=>"DONE") if $node eq "late";
exit 23 if $node eq "exit";
if ($node eq "ask" && $answer) {
    until (-e "finish-agent") { select undef,undef,undef,0.01 }
}
