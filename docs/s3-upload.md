# S3 Upload

The **S3 Upload** extension sends exported photos to storage that speaks
Amazon's S3 protocol: Amazon S3, Cloudflare R2, Backblaze B2, MinIO, and
services that accept S3 uploads. It ships with RAWmakase, disabled. Nothing is
sent anywhere until you turn it on, set it up and choose it for an export.

## Set it up

1. Open **Preferences > Extensions > S3 Upload** and turn it on.
2. Choose which of the four targets to **set up**, and fill in what your
   storage gave you:

| Setting | What to enter |
| --- | --- |
| Name | What **Send To** calls this target, such as Client site or Backup. A target without a name isn't listed |
| Endpoint | The storage's address, with `https://` (`http://` works for a server on your own network; photos then travel unencrypted) |
| Bucket | The bucket's name |
| Access key ID, Secret access key | A key that may write to the bucket. The secret key is kept in the system's credential store. Backblaze B2 doesn't take its master key here: add an application key for the bucket |
| Region | The bucket's region for Amazon S3. Most others, Backblaze B2 among them, take `auto` |
| Path-style URLs | Leave it on unless your storage asks for the bucket in the host name |

Each target has its own bucket and key, so one can be a client's site and
another a backup. A key limited to writing to its bucket is enough.
With a key that may also read, an existing file is found before the upload
rather than after it.

## Send an export

In the Export dialog, under **Export Location**, set **Send To** to the target
(**S3**, until you name it):

- **Bucket folder**: where in the bucket the files go, `2026/Wedding` for a folder in
  a folder. Empty, it is the name of the folder the export writes to. Photos
  exported beside originals in several folders have no such name, so enter one.
- **Replace existing**: off, a file that is already in the folder stays as it
  is, and the export's is reported as not sent. On, it is replaced.
- **Delete after upload**: on, each exported file is deleted from your computer
  once the storage has confirmed it. Files that weren't sent stay, whatever
  the reason: already in the bucket, failed, or the upload was stopped. So
  does a file that changed after it was sent, and the folder itself. Off, the
  default, nothing is deleted.

  They go once the whole upload is over, so After Export's Show in Finder
  still opens the folder, which then empties.

To keep these choices, save them as an export preset with **Bucket folder**
empty, and type the folder's name for each export.

The files are exported to the folder you chose first, as always. Each
is uploaded while the others are still being exported, three at a time. The top bar
shows how far the upload is, with a button that stops it, and then how many
files were sent. Open that line to see why a file wasn't. A dropped connection
or a busy server is tried three times; after three files in a row that can't
reach the server, the rest aren't tried.

- Cancelling the export finishes the files going up, and sends no others.
- Stopping the upload keeps what has arrived and sends no more.
- Two photos with the same file name in one export don't replace each other:
  the second is reported as not sent.

Files over 8 MiB go up in parts. If RAWmakase is quit or the connection lost
in the middle of one, the bucket may keep its parts, which aren't listed as a
file but take space: a lifecycle rule that removes incomplete multipart uploads
clears them.

With **Replace existing** off, the extension looks for the file first and then
also asks the storage to refuse the write if one is there (`If-None-Match`).
Storage that ignores that request still has the first check, which can miss a
file that another program writes in the same moment, and which a key that may
only write can't make.

A file reported as not confirmed was sent, but its answer got lost and the key
may not look it up. It may be in the bucket.

Metadata goes with the files as the export's **Metadata** setting writes it.
The catalog's own facts (ratings, labels, the photo's id) aren't sent.
