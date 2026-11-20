-- Data contoh untuk 2 simulator IED (docker-compose.sim.yml). HANYA untuk DB lokal/dev.
--
-- Simulator = `ied_simulator` dari iec61850-rs. Nama LD = argumen --name di docker-compose.sim.yml:
--   ied-sim-1 -> SIMIED1 (RTU 9001, REPORT lewat BRCB brcb01)
--   ied-sim-2 -> SIMIED2 (RTU 9002, POLLING)
-- Model per IED: XCBR1.Pos (DPC, sbo-with-enhanced-security), GGIO1.IntLo (SPS, interlock dari
-- GOOSE IED lain), MMXU1.Hz / PhV / A (MV), LLN0 dataset StatusDS + BRCB brcb01.
--
-- Rentang IOA virtual per jenis titik (usulan):
--   1001..  status      (FC ST)
--   2001..  measurement (FC MX)
--   3001..  kontrol     (FC CO)
--
-- CATATAN: insert ke master_datapoints hanya mengisi kolom yang dipakai FEP. Kolom hierarki
-- (id_station, id_level_voltage, ...) dibiarkan NULL. created_at/updated_at diisi manual karena
-- tabel buatan Sequelize tidak punya default untuk kolom itu.

BEGIN;

INSERT INTO iec61850s (id_rtu, ip_address, port, acquisition_mode, poll_interval_ms, general_interrogation_interval)
VALUES (9001, 'ied-sim-1', 102, 'REPORT',  2000, 300),
       (9002, 'ied-sim-2', 102, 'POLLING', 2000, 300);

INSERT INTO iec61850_report_controls (id_rtu, rcb_reference, trg_ops, intg_pd_ms)
VALUES (9001, 'SIMIED1/LLN0.BR.brcb01', 'dchg,qchg,integrity,gi', 10000);

-- (id_rtu, ioa, tag, object_reference, fc, cdc, deadband)
CREATE TEMP TABLE seed_points (
    id_rtu INTEGER, ioa INTEGER, tag TEXT, object_reference TEXT, fc TEXT, cdc TEXT, deadband DOUBLE PRECISION
) ON COMMIT DROP;

-- LD = SIMIED1 untuk 9001, SIMIED2 untuk 9002.
INSERT INTO seed_points
SELECT r.id_rtu, p.ioa, format('SIM%s_%s', r.id_rtu - 9000, p.suffix),
       format('SIMIED%s/%s', r.id_rtu - 9000, p.object), p.fc, p.cdc, p.deadband
FROM (VALUES (9001), (9002)) AS r (id_rtu)
CROSS JOIN (VALUES
    (1001, 'POS_ST',  'XCBR1.Pos',   'ST', 'DPC', NULL::DOUBLE PRECISION),
    (1002, 'INTLO',   'GGIO1.IntLo', 'ST', 'SPS', NULL),
    (2001, 'HZ',      'MMXU1.Hz',    'MX', 'MV',  0.01),
    (2002, 'PHV',     'MMXU1.PhV',   'MX', 'MV',  0.5),
    (2003, 'A',       'MMXU1.A',     'MX', 'MV',  0.5),
    (3001, 'POS_CO',  'XCBR1.Pos',   'CO', 'DPC', NULL)
) AS p (ioa, suffix, object, fc, cdc, deadband);

-- Dua statement terpisah (bukan CTE) supaya trigger unik bisa melihat baris master_datapoints.
INSERT INTO master_datapoints (id, id_rtu, ioa, tag, protocol, is_deleted, created_at, updated_at)
SELECT gen_random_uuid(), id_rtu, ioa, tag, 'IEC61850', FALSE, now(), now() FROM seed_points;

INSERT INTO master_datapoint_iec61850s (id_master_datapoint, object_reference, functional_constraint, cdc, deadband)
SELECT md.id, s.object_reference, s.fc, s.cdc, s.deadband
FROM seed_points s
JOIN master_datapoints md
  ON md.id_rtu = s.id_rtu AND md.ioa = s.ioa AND md.protocol = 'IEC61850' AND md.is_deleted = FALSE;

COMMIT;
