-- Balikan 0010_time_source.up.sql. FEP versi dengan time_source butuh kolom ini: turunkan FEP dulu.
ALTER TABLE master_datapoint_iec61850s DROP COLUMN IF EXISTS time_source;
ALTER TABLE iec61850s DROP COLUMN IF EXISTS time_source;
