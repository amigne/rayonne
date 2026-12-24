-- Stems of the words of a query, without the small ones unless there are no
-- others. Used to find which words to highlight in a text.
CREATE FUNCTION search_words(language text, query text) RETURNS text[]
LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT CASE cardinality(main)
        WHEN 0 THEN tsvector_to_array(search_vector(language, query)) ELSE main END
    FROM (SELECT tsvector_to_array(search_fold(to_tsvector(
        ('pg_catalog.' || language)::regconfig, query)::text)::tsvector) AS main) q
$$;
