# Research records

This folder holds the written reports of GTOpen's performance and modeling
studies, their scripts and figures, every file a report links to, and what the
app and the tests read. The overview is in [Notes for developers](../docs/development.md#research-records).

## Where the raw records are

The raw records behind the reports (measurements, logs, compiler output and
snapshots of old source, 86,660 files and 4.2 GB) are not in the current version. The
app does not use them, they made up nine tenths of every download, and their
long file names stopped `git clone` on Windows
([issue 325](https://github.com/MatthewPDingle/GTOpen/issues/325)).

Nothing was lost. They are in the project's history, unchanged, in the last
commit that had them:

- [research at that commit](https://github.com/MatthewPDingle/GTOpen/tree/70c66b46c16e6feeca67e354e4b61f4b872fad4f/research)
- [web/research at that commit](https://github.com/MatthewPDingle/GTOpen/tree/70c66b46c16e6feeca67e354e4b61f4b872fad4f/web/research)

A report may name such a file without linking to it: look for the same path there.

To put them back in a copy of your own, run these in its folder. The first brings
the whole history, more than 1 GB; leave it out in a copy that has it. A copy
made with `--depth 1` first needs the command in
[Save and update](../README.md#save-and-update):

```sh
git fetch --refetch --no-filter
git config core.longpaths true
git restore --overlay --source 70c66b46c16e6feeca67e354e4b61f4b872fad4f -- research web/research
```

Many scripts in `tools/research` read these records, so replaying an old study
needs this first.

## The reference solver

Some preflop studies compare GTOpen with "the reference solver". That is a
commercial solver whose answers were read from its screen. Since January 2027
these records, and the names of their files and folders, call it that and
nothing else. So a checksum recorded for one of these files is that of the
earlier text, and the raw records above and saves on the owner's computer keep
their earlier names.
