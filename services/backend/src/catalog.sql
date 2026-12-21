WITH relations AS (SELECT c.*, n.nspname FROM pg_class c JOIN pg_namespace n
            ON n.oid = c.relnamespace WHERE n.nspname IN ('public', 'account', 'sync'))
         SELECT jsonb_build_array('relation', nspname, relname, relkind, relpersistence,
                    relrowsecurity, relforcerowsecurity, relispartition)::text FROM relations
         UNION ALL
         SELECT jsonb_build_array('column', r.nspname, r.relname, a.attnum, a.attname,
                    format_type(a.atttypid, a.atttypmod), c.collname, a.attnotnull, a.attidentity,
                    a.attgenerated, pg_get_expr(d.adbin, d.adrelid))::text
            FROM relations r JOIN pg_attribute a ON r.oid = a.attrelid
            LEFT JOIN pg_attrdef d ON d.adrelid = r.oid AND d.adnum = a.attnum
            LEFT JOIN pg_collation c ON c.oid = a.attcollation
            WHERE r.relkind = 'r' AND a.attnum > 0 AND NOT a.attisdropped
         UNION ALL
         SELECT jsonb_build_array('constraint', r.nspname, r.relname, c.conname, c.convalidated,
                    pg_get_constraintdef(c.oid))::text
            FROM relations r JOIN pg_constraint c ON r.oid = c.conrelid
         UNION ALL
         SELECT jsonb_build_array('index', pg_get_indexdef(i.indexrelid), i.indisvalid)::text
            FROM relations r JOIN pg_index i ON r.oid = i.indrelid
         UNION ALL
         SELECT jsonb_build_array('trigger', r.nspname, r.relname, t.tgname, t.tgenabled,
                    CASE WHEN NOT t.tgisinternal THEN pg_get_triggerdef(t.oid) END)::text
            FROM relations r JOIN pg_trigger t ON r.oid = t.tgrelid
            WHERE NOT t.tgisinternal OR t.tgenabled <> 'O'
         UNION ALL
         SELECT jsonb_build_array('rule', pg_get_ruledef(w.oid), w.ev_enabled)::text
            FROM relations r JOIN pg_rewrite w ON r.oid = w.ev_class