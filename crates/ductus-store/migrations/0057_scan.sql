-- Upgrade: search by type (1.3.4b): a function reading MSH-9's type from a message's first bytes, for searching the hot store by type (the archive keeps it already).
-- Heavy: none

-- MSH-9's message code and trigger event (`ADT^A08`) of an HL7 v2 message, NULL for anything
-- else: the same as the archive's `message_type` (`archive::message_type`), for searching the hot
-- store by type, which doesn't keep it. It reads the first 512 bytes: MSH is the first segment.
-- A type with bytes that aren't ASCII reads differently from the archive's (escaped).
CREATE FUNCTION ductus_message_type(payload bytea) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    -- CASE, not AND: its conditions are tested in order (get_byte past the end is an error).
    SELECT CASE WHEN length(payload) < 8 OR substring(payload FOR 3) <> '\x4d5348'::bytea THEN NULL
                WHEN get_byte(payload, 3) >= 128 OR get_byte(payload, 4) >= 128 THEN NULL
                ELSE
        (SELECT nullif(left(concat_ws('^', nullif(split_part(nine, cs, 1), ''), nullif(split_part(nine, cs, 2), '')),
                            40), '')
         FROM (SELECT split_part(split_part(translate(encode(substring(payload FOR 512), 'escape'), E'\n', E'\r'),
                                            E'\r', 1), chr(get_byte(payload, 3)), 9) AS nine,
                      chr(get_byte(payload, 4)) AS cs) AS msh)
    END
$$;
