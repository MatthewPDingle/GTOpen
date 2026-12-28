// Names of saved things, as the disk sees them.

/** Windows and macOS take two names that differ only in upper and lower case
 *  for one file, macOS also two that write an accent differently. (Upper case,
 *  since "ß" and both small Greek sigmas are one letter there too.) */
export const fileKey = name => String(name).normalize('NFC').toUpperCase();

/** The one of `names` that a file called `name` would be written over. */
export const writtenOver = (names, name) => names.find(n => fileKey(n) === fileKey(name));
