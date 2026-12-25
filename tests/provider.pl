
open(my $probe,"-|","autopilot","answer","Q1","--approve","--json") or die;
my $denied=decode_json(do {local $/; <$probe>});
close $probe;
die unless ($? >> 8)==2 && $denied->{error}->{code} eq "invalid_request" && $denied->{error}->{message}=~/AUTOPILOT_ROLE/;

my $input = decode_json(do {local $/; <STDIN>});
my $q = $input->{request};
die unless $input->{assignment} && $q->{version} == 1;
my $node = $q->{nodeId};
my $id = "session-$node-1";
if ($node eq "check") {
    alarm 300;
    $| = 1;
    my $first = $q->{inputs}{subject} eq "A";
    my $reply = {response => {status=>"completed",message=>$first ? "fix-this" : "new-edition",
        outputs=>{accepted=>$first ? JSON::PP::false : JSON::PP::true}}};
    print STDERR "hidden-review\n";
    print encode_json({type=>"thread.started",thread_id=>"review-".$q->{attemptId}}),"\n";
    print encode_json({type=>"item.completed",item=>{type=>"agent_message",text=>encode_json($reply)}}),"\n";
    until (!$first || -e "verdict") {select undef,undef,undef,0.01}
    print encode_json({type=>"turn.completed"}),"\n";
    exit 0;
}
die if encode_json($input) =~ /--sandbox|--extra/;
my $answer = exists $q->{answer};
my $restoring = @{$input->{recovery}} > 0;
my $schema;
if ($codex) {
    die if exists $q->{artifactDir};
    die unless join(" ",@ARGV[0..2]) eq "exec --json --output-schema";
    open(my $file,"<",$ARGV[3]) or die;
    $schema = decode_json(do {local $/; <$file>});
    my @expected = ("--model", 'literal/$name', "-c", "model_reasoning_effort=".encode_json('hi"gh\tail'));
    if ($answer && !$restoring) {
        unshift @expected, "resume";
        push @expected, $id;
    }
    # --sandbox is an exec option, and must precede resume.
    unshift @expected, "--sandbox", "read-only", "--extra", "", "two words", "--extra", q{$HOME $(echo *) ' " ; \\};
    push @expected, "-";
    die unless encode_json([@ARGV[4..$#ARGV]]) eq encode_json(\@expected);
    if ($answer && !$restoring) {
        print STDERR "hidden-after-lost\n";
        print encode_json({type=>"turn.failed",error=>{code=>"session_not_found"}}),"\n";
        exit 1;
    }
    $id="second-session" if $restoring;
} else {
    die unless join(" ",@ARGV[0..4]) eq "-p --output-format stream-json --verbose --json-schema";
    $schema = decode_json($ARGV[5]);
    my @expected = ("--model", 'other;model', "--effort", 'future-level');
    push @expected, "--resume", $id if $answer;
    push @expected, "--extra", "claude only";
    die unless encode_json([@ARGV[6..$#ARGV]]) eq encode_json(\@expected);
}
die unless $schema->{properties}->{response};

if ($answer) {
    die unless $q->{answer} eq "$node\nline 2\n" && $q->{requestId} && !exists $q->{repair};
}

my $reply = {response => $answer ? {status=>"completed",message=>"ok",outputs=>{}} :
    {status=>"blocked",message=>"question from $node"}};
if (!$codex) {
    my $dir = $q->{artifactDir};
    die unless defined $dir && -d $dir && $dir !~ m{^/};
    die unless $input->{protocol} =~ /under the current request\.artifactDir/ &&
               $input->{protocol} =~ /relative to artifactDir/;
    open my $calls, ">>", "requests" or die;
    print $calls encode_json($q), "\n";
    close $calls or die;
    open my $note, ">", "$dir/note" or die;
    print $note "saved";
    close $note or die;
    $reply->{response}{outputs}{file} = "note" if $answer;
}
alarm 300;
$| = 1;
if ($codex) {
    print encode_json({type=>"thread.started",thread_id=>$id}),"\n";
    if (!$answer) {
        print encode_json({type=>"item.completed",item=>{type=>"reasoning",text=>"never-record-901487" x 8000}}),"\n";
        print encode_json({type=>"item.completed",item=>{type=>"agent_message",text=>"progress $_"}}),"\n"
            for 100..124;
        my $command = q{/bin/zsh -lc 'export CARGO_NET_OFFLINE=true CARGO_TARGET_DIR="/tmp/temporary build" TMPDIR=/tmp/task/; d=/tmp/task; b=$d/bin; export TERM=dumb; cargo check --offline}
            . "\n" . ("echo extra\n" x 40) . "echo end-of-command'";
        print encode_json({type=>"item.started",item=>{type=>"command_execution",id=>"tool-one",command=>$command}}),"\n";
        print '{"type":"item.completed","item":{"type":"command_execution","id":"tool-one","aggregated_output":"piece';
        open(my $ready,">","partial-ready") or die;
        close($ready) or die;
        until (-e "finish-line"){select undef,undef,undef,0.01}
        print ' complete","exit_code":0}}',"\n";
    }
} else {
    print encode_json($_),"\n" for
        {type=>"system",subtype=>"init",session_id=>$id,account=>"never-record-901487"},
        {type=>"assistant",message=>{content=>[
            {type=>"thinking",thinking=>"never-record-901487"},
            {type=>"text",text=>"[1/3] Checking \e[2Jproject"},
            {type=>"tool_use",id=>"tool-two",name=>"Read",input=>{file_path=>"src/second.rs"}}
        ]}};
    until (-e "finish-line"){select undef,undef,undef,0.01}
    print encode_json($_),"\n" for
        {type=>"assistant",message=>{content=>[
            {type=>"tool_use",id=>"parallel",name=>"Read",input=>{file_path=>"src/third.rs"}}
        ]}},
        {type=>"user",message=>{content=>[
            {type=>"tool_result",tool_use_id=>"parallel",is_error=>JSON::PP::false}
        ]}};
}
until (-e "finish-turn"){select undef,undef,undef,0.01}

if ($codex) {
    print encode_json($_),"\n" for
        {type=>"item.completed",item=>{type=>"agent_message",text=>encode_json($reply)}},
        {type=>"turn.completed"};
    # A long service-only suffix must not consume the visible tail.
    print qq({"type":"token_count","hidden":"private-packet"}\n) x 4000 if $restoring;
} else {
    # The combined stream is larger than the limit for an individual response.
    if ($answer) {
        my $record = '{"type":"user","message":{"content":"' . ("x" x 1048576) . '"}}';
        print "$record\n" for 1..9;
    }
    print encode_json($_),"\n" for
        {type=>"result",session_id=>$id,structured_output=>$reply,is_error=>JSON::PP::false,result=>"ignore"},
        {type=>"system",subtype=>"task_notification"};
}
