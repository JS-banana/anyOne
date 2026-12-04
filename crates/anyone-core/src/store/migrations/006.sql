-- UTC microseconds and the actual launch directory (raw platform path bytes).
ALTER TABLE sessions ADD COLUMN dispatched_at INTEGER;
ALTER TABLE sessions ADD COLUMN vendor_data_dir BLOB;
