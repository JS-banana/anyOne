-- Older versions allowed deletion of the only default in a nonempty group.
UPDATE launch_profiles AS profile SET is_default = 1
WHERE NOT EXISTS (
    SELECT 1 FROM launch_profiles AS existing
    WHERE existing.agent_kind = profile.agent_kind AND existing.is_default = 1
)
AND profile.id = (
    SELECT id FROM launch_profiles WHERE agent_kind = profile.agent_kind
    ORDER BY sort_order, id LIMIT 1
);
