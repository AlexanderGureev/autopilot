#!/usr/bin/perl
use strict;
use warnings;
use JSON::PP;
use File::Basename qw(basename);
use Cwd qw(getcwd abs_path);

my $codex = basename($0) eq 'codex';
if ($ARGV[-1] eq '--help') {
    print $codex ? "exec resume SESSION_ID --json --output-schema" : "--print --resume --output-format stream-json --verbose --json-schema";
    exit;
}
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
if ($q->{nodeId}=~m{/impl$}) {
    my $instruction=$payload->{assignment}->{instruction};
    die unless $instruction=~/\$impl\b/ && $instruction=~/request\.inputs\.spec\b/;
    die unless $q->{inputs}->{base} && -f $q->{inputs}->{spec};

    my $spec=$q->{inputs}->{spec};
    my ($num)=$spec=~m{/([0-9]+)-};
    write_file("$ENV{HOME}/$id",getcwd());
    until (-f "$ENV{HOME}/go"){select undef,undef,undef,0.01}
    if ($id eq "J3"){die unless -f 'J1.txt' && -f 'J2.txt'}
    mkdir "spec/archive" unless -d "spec/archive";
    my $archive=$spec;
    $archive=~s/actual/archive/;
    open(my $source, '<', $spec) or die;
    my $verdict = (grep { /\[владелец\]/ } <$source>) ? "OWNER" : "OK";
    close $source or die;
    rename($spec,$archive) or die;
    $archive=~s/.md$/-log.md/;
    write_file($archive,"# $num. task: лог\nСостояние — выполнена\n## Ревью\nНезависимый подагент, находок нет\n## Готовность\n| 1. Код | $verdict | smoke |\n| Общая проверка проекта | OK | verify |\n");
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
