use strict;
use warnings;
use JSON::PP;
die if exists $ENV{TEST_SECRET};
my $q = decode_json(do {local $/; <STDIN>});
my $id = $q->{nodeId};
die if ($id eq "write") != exists $q->{artifactDir};

sub contents {
    my $path=shift;
    die if $path =~ m{^/} || $path eq "draft";
    open(my $f,"<",$path) or die;
    return do {local $/; <$f>};
}

my $result={status=>"completed",message=>"ok",outputs=>{}};
open(my $trace,">>","trace") or die;
print $trace "$id\n";
close $trace;
if ($id eq "write") {
    die unless $q->{inputs}->{topic} eq "topic";
    my $revision="A";
    if (exists $q->{repair}) {
        my $previous=$q->{previousOutputs};
        die if exists $q->{answer} || exists $q->{requestId};
        die unless $previous->{summary}->{value}->{revision} eq "A";
        die unless contents($previous->{draft}->{value}) eq "A";
        die unless $previous->{draft}->{revision} == $previous->{summary}->{revision};
        my @comments=@{$q->{repair}};
        die unless @comments==2;
        for my $name ("facts","review") {
            my $item=shift @comments;
            die unless $item->{nodeId} eq $name && $item->{message} eq "$name\nfix" &&
                $item->{output} eq "draft" && $item->{attemptId} eq "1:write:1";
        }
        $revision="B";
    }
    open my $requests, ">>", "requests" or die;
    print $requests encode_json($q), "\n";
    close $requests or die;
    open(my $f,">","$q->{artifactDir}/draft") or die;
    print $f $revision;
    close $f;
    $result->{outputs}={draft=>"draft",summary=>{revision=>$revision}};
} elsif ($id eq "export") {
    die unless contents($q->{inputs}->{document}) eq "B";
    die unless $q->{inputs}->{summary}->{revision} eq "B";
} else {
    my $path=$q->{inputs}->{subject};
    my $rev=contents($path);
    open(my $f,">",$path) or die;
    print $f "changed";
    close $f;
    die unless $rev eq "A" || $rev eq "B";
    print STDERR "$id version $rev\n";
    $result->{outputs}={accepted=>($rev eq "B" ? JSON::PP::true : JSON::PP::false)};
    $result->{message}="$id\nfix";
}
print encode_json($result);
