-- Apply once to the cluster store under BEGIN IMMEDIATE before segmented activation.
-- Existing attempts retain the shared VIP, including interrupted preparations.
ALTER TABLE activation_attempt ADD COLUMN nephos_vip_address TEXT;
ALTER TABLE activation_attempt ADD COLUMN nephos_vip_prefix_len INTEGER;
ALTER TABLE activation_attempt ADD COLUMN nephos_vlan_id INTEGER CHECK (
        (nephos_vip_address IS NULL AND nephos_vip_prefix_len IS NULL AND nephos_vlan_id IS NULL)
        OR (nephos_vip_address IS NOT NULL AND length(trim(nephos_vip_address)) > 0
            AND nephos_vip_prefix_len IS NOT NULL AND nephos_vip_prefix_len BETWEEN 1 AND 32
            AND nephos_vlan_id IS NOT NULL AND nephos_vlan_id BETWEEN 1 AND 4094)
    );

DROP TRIGGER activation_attempt_immutable;
CREATE TRIGGER activation_distinct_vip BEFORE INSERT ON activation_attempt
WHEN NEW.nephos_vip_address = (SELECT vip_address FROM cluster WHERE id=1)
BEGIN SELECT RAISE(ABORT, 'dedicated Nephos VIP must differ from the Strata VIP'); END;

CREATE TRIGGER activation_attempt_immutable BEFORE UPDATE ON activation_attempt
WHEN OLD.outcome IS NOT NULL OR OLD.id <> NEW.id OR OLD.prepare_index <> NEW.prepare_index
  OR OLD.nephos_vip_address IS NOT NEW.nephos_vip_address
  OR OLD.nephos_vip_prefix_len IS NOT NEW.nephos_vip_prefix_len
  OR OLD.nephos_vlan_id IS NOT NEW.nephos_vlan_id
BEGIN SELECT RAISE(ABORT, 'activation result and request identity are immutable'); END;
