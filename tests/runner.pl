use strict;
use warnings;
use JSON::PP;

die if exists $ENV{TEST_SECRET};
die unless ($ENV{USER} // '') eq "autopilot-fixture";
die unless @ARGV == 3 && $ARGV[0] eq 'two words' && $ARGV[1] eq q{literal 'q' "$HOME"; *} && $ARGV[2] eq '';

# Both pipes must drain before the program can consume the large request.
for (1 .. 128) {
    print STDOUT ' ' x 4096;
    print STDERR 'D' x 4096;
}

print STDERR "\nlast diagnostic\n";

my $raw = do { local $/; <STDIN> };
my $request = decode_json($raw);
die unless index($request->{inputs}->{raw}, q{literal 'q' "$HOME"; * }) == 0;
open(my $file, '>', "$ENV{AUTOPILOT_OUTPUT_DIR}/request") or die;
print $file $raw;
close $file or die;

print encode_json({
    status => 'completed',
    message => "1. line\n\n| table |\n|---|\n| x |",
    outputs => {size => length($request->{inputs}->{raw})}
});
