# Changelog

All notable changes to Pagebara are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.3.2] - 2026-12-11

### Changed

- **The macOS disk image is signed and notarised.** macOS now opens Pagebara without the
  warning about an unidentified developer. The Windows installer is not signed yet.

## [0.3.1] - 2026-12-02

The first published 0.3 release. It also brings everything listed under 0.3.0, which was
prepared but not published on its own.

### Added

- **The security shield shows how a PDF did.** As a PDF opens, the shield beside Save turns
  green when nothing suspicious was found, orange when something was blocked or needs a
  look, and red for a malware match. For the first few PDFs a note under the shield says
  the file was checked.
- **Document security reads at a glance.** The report starts with a verdict and what it
  means, then has a line each for scripts, actions, links, attachments and the malware
  scan, so a clean PDF shows what was checked too. A PDF that tried to run JavaScript now
  says that Pagebara doesn’t run scripts, so nothing ran.
- When ClamAV isn’t running on your device, the report says so and links to the setup
  steps on the Pagebara website, instead of offering a scan that cannot run. The switch to
  scan every PDF before it opens appears there once ClamAV answers.
- **Amazynk and Discord on the welcome screen.** A quiet line at the bottom links to
  amazynk.com and the Discord community. All tools and the macOS Help menu have
  **Visit amazynk.com**.

### Changed

- The strip over the page after Pagebara blocked something says what the PDF tried and
  what Pagebara did about it.

## [0.3.0] - 2026-11-30

### Added

- **Inspect before sharing** in All tools lists document actions, attachment entries,
  metadata, signatures and earlier revisions. Save a separate copy with selected entries
  removed, including metadata and associated files in nested dictionaries. Pagebara
  checks the copy before making it available. If selected data is still reachable, or
  the file structure or its revision history is incomplete, the copy cannot be exported.

- The sharing inspector now lists page locations for privacy findings, compares printed
  link hosts with their destinations, and reads QR destinations locally. It identifies
  common attachment types, checks nested PDFs and ZIPs within limits, and can copy a JSON
  report that includes skipped checks. Possible failed redactions and mismatches appear first.
  Show a finding to highlight its location and return without losing your removal choices.
  Before saving, the inspector warns when covered text will still be readable in the copy.
  It locates text beneath opaque light or colored rectangles and unmasked images, including
  tight covers, filled annotations, and several rectangles drawn together. A covered word
  on a searchable scan raises a warning. An ordinary OCR layer appears as a document detail.

- When you open a PDF, Pagebara warns about JavaScript, automatic actions, blocked links,
  and executable attachment names. **Review security** shows what triggered the warning
  and lets you close the document. Turn on local ClamAV scanning to block signature matches
  before a file opens.
- **Document security** and **Inspect before sharing** are available beside Save.
  In smaller windows their labels collapse to icons so the file menu stays within reach.
  Opening a PDF that asks to run JavaScript shows **JS action blocked**. The security
  report explains when the script was set to run.
  Dismissing the warning keeps a marked shield on that PDF. The **Security** command
  group and macOS menu also offer both reviews and a whole-file scan.
- From a sharing finding you can mark a covered area, preview it, and verify the redacted copy.
  The inspector checks pages inside attachments and can scan their contents with local ClamAV.

### Fixed

- Web links in PDFs and form buttons show the destination host before opening. Local
  paths, custom protocols and addresses with sign-in details are blocked.
- Folder indexing and file-manager previews limit how much of a PDF they read and how
  much memory their decoders can reserve. Nested drawings share a limit with the page
  instructions that invoke them. Folder indexing can stop between pages.
- Damaged progressive JPEGs embedded in a PDF now render consistently when decoded
  across multiple threads.

### Security

- Updated the URL parser and the cryptography library used to verify update signatures.
  The updates address [RUSTSEC-2026-0592](https://rustsec.org/advisories/RUSTSEC-2026-0592.html)
  and [RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620.html).

## [0.2.4] - 2026-11-26

### Fixed

- **Check marks and other dingbats on Windows.** A PDF that uses the ZapfDingbats font
  without carrying it, which is how most forms draw the mark in a ticked check box, was
  drawn with Wingdings on Windows: the check mark came out as a stack of pages, the cross
  as a computer mouse, the star as a pointing hand. Pagebara now uses Segoe UI Symbol,
  which has the right characters. Converting such a file to PDF/A, which failed on
  Windows with "font ZapfDingbats is not embedded", works too.
- **Saving or optimizing a damaged PDF could change which pages it has.** In a damaged
  file the list of pages can be labelled as one of the file's internal containers, which
  a full save and Optimize write anew. They left that list out, and the saved file then
  showed the pages a repair scan found instead: sometimes more, sometimes fewer. An
  object the file still refers to is now kept, whatever its label says. A damaged file
  with no list of pages at all could come out with one empty page; it now stays as it
  was.
- **A damaged PDF could open with no pages.** When a file's index of its own contents
  left the pages out, Pagebara found them only after something else had made it search
  the file, so the same file could show no pages when opened and all of them after a
  save. It now searches the file before deciding that there are no pages.

## [0.2.3] - 2026-11-25

### Added

- **Print from Explorer on Windows.** Right-clicking a PDF and choosing Print opens it in
  Pagebara with the print dialog, when Pagebara is the app that opens PDFs.
- **No fill for drawings.** In Edit, the fill colours of a drawing end with a No fill
  swatch, in the panel and under the toolbar's colour button: one click takes away a
  coloured background and leaves the drawing's outline as it is. Before, the way was to
  drag Opacity to 0, which hid the outline too. Choosing a colour brings the fill back,
  also for a drawing that was faded out to nothing.

### Changed

- **The Windows installer no longer touches the PDF app of other users.** It used to make
  Pagebara the app for PDFs for every user who had not chosen one, and uninstalling could
  then leave those users with no app for PDFs at all. It now only adds Pagebara to Open
  with and to Settings › Apps › Default apps, where you choose. After updating from an
  earlier version Windows may ask once which app opens PDFs.
- **Uninstalling on Windows takes the system integration with it.** Thumbnails, the
  preview pane, the context menu and Send to that you turned on in Settings are removed
  first, instead of being left pointing at files that are gone. The Windows Search filter
  is for all users: remove it in Settings › System integration before uninstalling.
- A Pagebara pinned to the Windows taskbar is now the same button as its open window, with
  the jump list on it.

### Fixed

- **No console window on Windows.** Starting Pagebara from the Start menu, from Explorer
  or by opening a PDF showed a black console window beside the app, and closing that
  window closed Pagebara. It is gone. On the command line Pagebara still prints to the
  terminal it was started from; the Command Prompt does not wait for it, so a batch file
  that needs the result uses `start /wait pagebara …`.
- **Signatures on Windows are checked against the certificates Windows trusts.** Pagebara
  found no root certificates on Windows, so every signature read "signer not trusted"
  until its certificate was added by hand. It now uses the Windows certificate store, your
  organisation's certificates included.
- File dialogs on Windows stay in front of the Pagebara window they belong to, instead of
  being able to end up behind it.
- Saving on Windows no longer fails at once when another program has the file open for a
  moment (a virus scanner, the search index, a sync app): Pagebara tries for two seconds
  first.
- On a processor too old for Pagebara (before Intel Haswell or AMD Zen), it now says so
  instead of ending without a word; this is for every system.
- When Pagebara cannot start on Windows, or has to close because of an internal error, a
  message says why. Until now it closed silently.

## [0.2.2] - 2026-11-24

### Added

- **More from Amazynk.** Settings › About lists Zynk (sends files straight between your
  devices), Specular (a viewer for photos, RAW, video and audio) and, on Linux, Dozed
  (freezes background apps there), each with its icon, what it runs on, and a link that
  opens the app's page in your browser, where its downloads are. Pagebara downloads nothing
  itself.
- **A menu bar on macOS.** After the Pagebara menu the bar now has File, Tools, Protect and
  sign, Output tools and View, with the commands of the All tools list under the same
  names, then Window and Help. A command that cannot run now is greyed, as in the list.
  Until now the bar had only the Pagebara menu.

### Changed

- **Settings › About is tidier.** The links to amazynk.com and Discord are in the header
  under the version, in place of a card of their own.

### Fixed

- A damaged file whose page tree leads to a stream instead of a page no longer counts the
  stream as a blank page, which optimizing the file then lost. The same goes for a page
  numbered as object 0, which no saved file can hold.

## [0.2.1]

The first release with the changes of 0.2.0, whose Linux and Windows packages did not
build.

### Fixed

- Optimizing a damaged file no longer loses a page when two of its pages have the same
  incomplete dictionary: they were merged into one.
- A damaged JBIG2 image with an end marker in the middle of its data no longer takes
  seconds to show; decoding stops at the marker.
- Redacting part of a text filled with a large pattern no longer makes the top edge of
  the letters left a little lighter.

## [0.2.0]

Tagged but not released: its Linux and Windows packages did not build.

### Added

- **Read aloud voices.** The read-aloud bar has a voice menu listing the voices installed on
  the system: Speech Dispatcher's voices on Linux (Piper, RHVoice and the others), macOS
  voices, Windows voices. By default the most natural voice installed for the text's
  language reads, so a downloaded Premium or Enhanced voice is used without choosing it.
  When only robotic voices are installed, the menu says where to get better ones.

### Changed

- **The library for thousands of documents.** Search finds documents by file name and
  title as well as by their text, and lists each document once: names and titles first,
  then text, with recently opened documents and those with more matching pages first.
  A text match opens at its page with the words found there. Matches start a word, so
  "lease" no longer finds "please". Searching a large library is many times faster.
- **A new look for the library.** Each document shows a picture of its first page (made
  in the background and kept, a padlock for one that needs a password), its name without
  `.pdf`, the folder it is in and its pages, on cards under Recent and In your folders.
  The tool bar shows how many documents there are, and a line along it fills while
  indexing; the folders, with the number of documents in each, are under a Folders menu.
- The library's list is made only for the rows in view, so it stays quick however many
  documents there are. It has a scroll bar, scrolls from anywhere across the window, and
  Up, Down, Page Up, Page Down, Home and End move through it; Enter in the search field
  opens the first match. While a folder is being indexed for the first time, its
  documents show up as they are read.

### Fixed

- The reading view scrolls to the end of the document. Each paragraph counted as one line
  in its length, so with long paragraphs it stopped after the first page or two.
- The reading view follows the page number: the tool row's arrows, a typed page number,
  the outline, links and Left and Right go to that page in the reading view, and it opens
  at the page you were reading instead of the first page. Scrolling it updates the page
  number, and Show pages returns to the page you reached. It has a scroll bar, Home and
  End go to the start and the end, and a click on the text gives the keys back to it.
- Saving a damaged file whose trailer names object 0 as the catalog, when the file has no
  such object, no longer crashes the app.
- The Linux AppStream file names its developer in the form AppStream accepts.

## [0.1.0]

The first public release.

### Added

- **Our own PDF engine in safe Rust.** A parser with repair, encryption, incremental and
  full saving; a renderer with colour management, transparency and shadings; font programs;
  and JPEG, JPEG 2000, JBIG2, CCITT, PNG and Flate decoders.
- **A desktop app for Linux, Windows and macOS.** The toolbar holds the document's name, the
  modes (View, Annotate, Fill & Sign, Edit, Organize), search, All tools and Save. One row
  under it has undo, the tools of the chosen mode with their names, colour and size, and the
  page and zoom. Tabs, undo and redo, thumbnails, outline, links, reading layouts and page
  colours, a reading view, presenting, and bookmarks.
- **All tools** (Ctrl+K) lists every command, the recent files included, and narrows as you
  type.
- **Search.** Find lists each match with its page number and a line of context, and can
  match capitalization, whole words, or both. Command+G on macOS, or F3 on Windows and
  Linux, goes to the next result from the page. Text selection and copy, and a library that
  searches a folder of PDFs.
- **Live text.** Text in pictures (screenshots, scans, titles drawn as outlines) becomes
  selectable and copyable when the pointer rests on it, or with a long press on phones,
  without changing the document. Copied text keeps columns, table rows, line breaks and code
  indentation. Builds that carry the text detection and Latin models
  (`packaging/ocr-bundle.sh`) do this offline.
- **Annotations.** Highlight, underline, strike-out, ink, shapes, arrows, text boxes and
  sticky notes with replies. Text selected before choosing Highlight or Redact is marked at
  once, and each drawing tool remembers its colour.
- **Editing page text**, with the text colour and size beside Bold and Italic in the tool
  row. Dragging a handle past the opposite edge mirrors the selection.
- **Filling in forms**, with generated appearances, reset and flattening.
- **Preparing forms.** Text (multiline, comb, password, maximum length), date, check box,
  radio button, drop-down, list box, button and signature fields, created, moved and resized
  with snapping, aligned, distributed, duplicated, copied to other pages, renamed and
  removed; field properties, tab order, and fields detected from the lines, underscores and
  boxes of printed forms.
- **Form data.** FDF and XFDF export and import (XFDF with comments), in the apps and as
  `pagebara --action fdf-export | fdf-import | xfdf-export | xfdf-import | detect-fields`.
- **Signing.** A signature library (photographed signatures with background removal, or
  drawn ones), and digital signatures: PAdES/CMS signing and verification, timestamps, LTV
  and digital IDs.
- **Page organisation.** Rotate, duplicate, delete, reorder, insert, extract, split,
  combine, crop, and page labels.
- **True redaction with verification.**
- **Text recognition** (PP-OCRv5) with an invisible, searchable text layer. Models that a
  build does not carry are downloaded on request.
- **Password protection and permissions.**
- **Printing with a preview.**
- **Accessibility.** Screen reader support in tagged reading order, read aloud, keyboard
  use, high contrast and larger text.
- **Vim keys over the pages** (Settings > Editing, off by default): motions, counts, marks,
  search, visual mode with yank, the `:` command line and tabs. `:help` lists them.
- **Settings** under General, Editing, System and About, with a document preview for each
  appearance choice. About has the version, the licences, the Amazynk website and the
  community Discord.
- **Finder Quick Actions on macOS**, turned on one at a time from the Pagebara menu.
- **A phone and tablet app for Android and iOS** (`apps/mobile`) on the same engine, with
  page colours and live text. It is built in CI and is not packaged for release yet.
- **Packages.** AppImage, .deb, MSI and DMG.

[Unreleased]: https://github.com/amazynk/pagebara/compare/v0.3.2...HEAD
[0.3.2]: https://github.com/amazynk/pagebara/releases/tag/v0.3.2
[0.3.1]: https://github.com/amazynk/pagebara/releases/tag/v0.3.1
[0.2.4]: https://github.com/amazynk/pagebara/releases/tag/v0.2.4
[0.2.3]: https://github.com/amazynk/pagebara/releases/tag/v0.2.3
[0.2.2]: https://github.com/amazynk/pagebara/releases/tag/v0.2.2
[0.2.1]: https://github.com/amazynk/pagebara/releases/tag/v0.2.1
[0.2.0]: https://github.com/amazynk/pagebara/releases/tag/v0.2.0
[0.1.0]: https://github.com/amazynk/pagebara/releases/tag/v0.1.0
