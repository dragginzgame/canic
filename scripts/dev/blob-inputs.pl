#!/usr/bin/env perl
# Fingerprint the immutable Blob source selected by Cargo and both consumer locks.
# No supplier files, Git index or lockfiles are modified.
use strict;
use warnings;
use Digest::SHA qw(sha256_hex);
use File::Find qw(find);
use JSON::PP;
open my $metadata_fh, '-|', 'cargo', 'metadata', '--locked', '--format-version', '1', '--manifest-path', 'qualification/Cargo.toml' or die "metadata: $!";
my $output = do { local $/; <$metadata_fh> };
unless (close $metadata_fh) {
    my $status = $?;
    my $code = $status < 0 ? 1 : ($status & 127) ? 128 + ($status & 127) : $status >> 8;
    warn "cargo metadata failed for qualification/Cargo.toml (exit $code)\n";
    exit $code;
}
my $metadata = decode_json($output);
my %locks;
my %consumer;
for my $path (qw(Cargo.lock qualification/Cargo.lock)) {
    open my $fh, '<:raw', $path or die "$path: $!";
    local $/;
    $locks{$path} = <$fh>;
    $consumer{$path} = sha256_hex($locks{$path});
}
my %suppliers;
for my $name (qw(ic-blob-storage ic-blob-storage-wire)) {
    my @packages = grep { $_->{name} eq $name } @{$metadata->{packages}};
    @packages == 1 or die "expected one $name supplier";
    my $package = $packages[0];
    my $source = $package->{source} // '';
    $source eq 'registry+https://github.com/rust-lang/crates.io-index'
        or die "$name must use its locked registry archive";
    my $version = $package->{version};
    my $identity = qq{name = "$name"\nversion = "$version"\nsource = "$source"\n};
    my ($checksum) = $locks{'qualification/Cargo.lock'} =~ /\Q$identity\Echecksum = "([a-f0-9]{64})"/;
    defined $checksum or die "missing archive checksum for $name";
    for my $path (keys %locks) {
        index($locks{$path}, $identity . qq{checksum = "$checksum"}) >= 0
            or die "$path does not select the qualified $name archive";
    }
    my $dir = $package->{manifest_path};
    $dir =~ s{/Cargo\.toml$}{} or die 'unexpected supplier layout';
    my @files = map { "$dir/$_" } qw(Cargo.toml Cargo.toml.orig .cargo_vcs_info.json);
    find({ no_chdir => 1, wanted => sub { push @files, $File::Find::name if -f $_ } }, "$dir/src");
    my %hashes;
    for my $path (@files) {
        open my $fh, '<:raw', $path or die "$path: $!";
        local $/;
        $hashes{substr($path, length($dir) + 1)} = sha256_hex(<$fh>);
    }
    $suppliers{$name} = {source => $source, version => $version, archive_sha256 => $checksum, files => \%hashes};
}
print JSON::PP->new->canonical->pretty->encode({suppliers => \%suppliers, consumer_locks => \%consumer});
