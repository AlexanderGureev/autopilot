
use Cwd qw(getcwd abs_path);
my $payload=decode_json(do {local $/; <STDIN>});
my $q=$payload->{request};
my $id=$q->{jobId};
my $session="session-$q->{nodeId}";
my $result={status=>'completed',message=>"from $session",outputs=>{}};
sub write_file{
    my ($path,$text)=@_;
    open(my $f,">",$path) or die "$path: $!";
    print $f $text;
    close $f or die;
}
die if abs_path($q->{workspace}) ne getcwd();
if ($q->{nodeId}=~m{/candidate$}) {
    my $w=$payload->{work};
    die unless $w->{target} && $w->{source} && $w->{diagnostic};
    if (-e "$ENV{HOME}/mixed" && $w->{candidate}) {
        $result={status=>'blocked',message=>'Please edit result.txt'} unless exists $q->{answer};
    } else {
        write_file("result.txt", $w->{candidate} ? "one two\n" : "two\n");
    }
}elsif ($q->{nodeId}=~m{/impl$}) {
    my $instruction=$payload->{assignment}->{instruction};
    die unless $instruction=~/request\.inputs\.spec\b/;
    die unless $payload->{work}->{base};

    my $spec=$q->{inputs}->{spec};

    write_file("$ENV{HOME}/$id",getcwd());
    until (-f "$ENV{HOME}/go" || -f "$ENV{HOME}/go-$id"){select undef,undef,undef,0.01}
    if ($id eq "J3" && -f "$ENV{HOME}/go"){die unless -f 'J1.txt' && -f 'J2.txt'}
    mkdir "spec/archive" unless -d "spec/archive";
    my $archive=$spec;
    $archive=~s/actual/archive/;
    die if -f $archive && -f $spec;
    rename($spec,$archive) or die unless -f $archive;
    die unless -f $archive;
    $archive=~s/.md$/-log.md/;
    write_file($archive,"+++\nformat=1\nstate='completed'\n+++\n1. Smoke test passed.\nProject check passed.\n");
    if (-f "$ENV{HOME}/invalid-log") {
        write_file($archive,"\xff");
        unlink "$ENV{HOME}/invalid-log";
    }
    if (-f '.env') {
        open(my $rules, ">>", ".gitignore") or die;
        print $rules "dist/\n";
        close $rules or die;
        mkdir "dist" or die;
        write_file("dist/build","built");
        mkdir ".venv" or die;
        write_file(".venv/.gitignore","*\n");
        write_file(".venv/first","one");
        write_file(".venv/last","two");
    }
    write_file("$id.txt",$session);
}elsif ($q->{nodeId}=~/architecture|performance/){
    die unless -f "$id.txt" && $q->{inputs}->{subject};
    $result->{outputs}->{accepted}=JSON::PP::true;
}elsif ($q->{nodeId}=~/audit/){
    die unless -f 'J1.txt' && -f 'J2.txt';
}
my $reply={response=>$result};
if ($codex){
    print encode_json($_),"\n" for ({type=>"thread.started",thread_id=>$session},
        {type=>"item.completed",item=>{type=>"agent_message",text=>encode_json($reply)}},
        {type=>"turn.completed"});
}else{
    print encode_json({type=>"result",session_id=>$session,structured_output=>$reply});
}
