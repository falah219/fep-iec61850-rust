-- USULAN (review tim). Sumber waktu RTU_DATAS / DATAPOINTS per IED dan per titik.
-- Efektif: master_datapoint_iec61850s.time_source -> iec61850s.time_source -> 'RTU'.
-- 'RTU'    = atribut t -> waktu entri report -> jam server (perilaku lama)
-- 'SERVER' = selalu jam server FEP (time_desc SERVER). Flag quality (termasuk CLOCK_NOT_SYNC) tetap dihitung.
-- Tanpa default, tanpa backfill: baris lama tetap NULL = perilaku lama.
-- FEP membaca kolom ini di load_rtus / load_points: jalankan migrasi ini SEBELUM deploy FEP versi ini.

ALTER TABLE iec61850s
    ADD COLUMN IF NOT EXISTS time_source TEXT NULL CHECK (time_source IN ('RTU', 'SERVER'));

ALTER TABLE master_datapoint_iec61850s
    ADD COLUMN IF NOT EXISTS time_source TEXT NULL CHECK (time_source IN ('RTU', 'SERVER'));

COMMENT ON COLUMN iec61850s.time_source IS
    'Sumber waktu RTU_DATAS/DATAPOINTS IED ini: RTU (atribut t / waktu entri report) atau SERVER (jam FEP). NULL = RTU';
COMMENT ON COLUMN master_datapoint_iec61850s.time_source IS
    'Sumber waktu titik ini: RTU atau SERVER. NULL = ikut iec61850s.time_source';
