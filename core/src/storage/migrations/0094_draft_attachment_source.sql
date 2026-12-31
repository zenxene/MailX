-- Where a draft attachment's bytes came from (local file path vs embedded
-- bytes vs forwarded from the original message). Existing rows were not
-- read through the attachment tool's filePath branch, so they default to
-- 'embedded'. `source_file_name` keeps the original file name of a local
-- file so the send confirmation can show what was actually read.
ALTER TABLE draft_attachments ADD COLUMN source TEXT NOT NULL DEFAULT 'embedded'
    CHECK (source IN ('embedded', 'local_file', 'forwarded'));
ALTER TABLE draft_attachments ADD COLUMN source_file_name TEXT
    CHECK (source_file_name IS NULL OR length(source_file_name) BETWEEN 1 AND 255);
