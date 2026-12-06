#!/usr/bin/env python3
"""Record the databases a real Ignition gateway wrote its SQL tag history to as test fixtures.

    record-real.py PG_CONTAINER MARIADB_CONTAINER

Dumps every sqlth_* and sqlt_data_* table as the gateway created them, schema and rows, from a
PostgreSQL container (database and user `ignition`) and a MariaDB container (database `ignition`,
root password `ignition`), into real-pg.sql and real-mysql.sql beside this script. Each fixture
creates the database `ignition_real` and gives the tests' read-only login `historian_ro` (made by
pg-fixture.sql / mysql-fixture.sql, which run first) SELECT on it. The MySQL one also loads on
MySQL 8.4: MariaDB-only collations and the dump's sandbox line are taken out.

Recorded 2026-12-06 from Ignition 8.3.11 (see apps/voltrus-tools/docs/historian.md, "Tested against
a real gateway").
"""
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def run(*cmd):
    return subprocess.run(cmd, check=True, capture_output=True, text=True).stdout


def pg(container):
    tables = run('docker', 'exec', container, 'psql', '-U', 'ignition', '-d', 'ignition', '-Atc',
                 "SELECT tablename FROM pg_tables WHERE schemaname = 'public' "
                 "AND (tablename LIKE 'sqlth%' OR tablename LIKE 'sqlt_data%') ORDER BY 1").split()
    args = ['docker', 'exec', container, 'pg_dump', '-U', 'ignition', '-d', 'ignition', '--no-owner',
            '--no-privileges', '--inserts', '--rows-per-insert=500']
    for t in tables:
        args += ['-t', f'public.{t}']
    dump = run(*args)
    # pg_dump empties search_path; the fixture runs after another init script, so restore it after.
    dump = '\n'.join(l for l in dump.splitlines() if not l.startswith('\\restrict') and not l.startswith('\\unrestrict'))
    head = ('-- Recorded from a real Ignition 8.3.11 gateway (SQL tag history to PostgreSQL 16) by\n'
            '-- record-real.py; do not edit by hand. Loads after pg-fixture.sql.\n'
            'CREATE DATABASE ignition_real;\n\\connect ignition_real\n')
    tail = ('\nSELECT pg_catalog.set_config(\'search_path\', \'public\', false);\n'
            'GRANT USAGE ON SCHEMA public TO historian_ro;\n'
            'GRANT SELECT ON ALL TABLES IN SCHEMA public TO historian_ro;\n')
    return head + dump + tail


def mysql(container):
    tables = run('docker', 'exec', container, 'mariadb', '-uroot', '-pignition', '-N', '-e',
                 "SELECT table_name FROM information_schema.tables WHERE table_schema = 'ignition' "
                 "AND (table_name LIKE 'sqlth%' OR table_name LIKE 'sqlt\\_data%') ORDER BY 1").split()
    dump = run('docker', 'exec', container, 'mariadb-dump', '-uroot', '-pignition', '--skip-comments',
               '--skip-dump-date', '--no-tablespaces', '--skip-add-locks', '--skip-disable-keys',
               '--net-buffer-length=60000', 'ignition', *tables)
    lines = [l for l in dump.splitlines() if 'enable the sandbox mode' not in l]
    dump = '\n'.join(lines)
    dump = re.sub(r'\s*COLLATE[= ]utf8mb4_uca1400_ai_ci', '', dump)
    head = ('-- Recorded from a real Ignition 8.3.11 gateway (SQL tag history to MariaDB 11.4) by\n'
            '-- record-real.py; do not edit by hand. Loads after mysql-fixture.sql, on MySQL 8.4 and MariaDB 11.4.\n'
            'CREATE DATABASE ignition_real;\nUSE ignition_real;\n')
    tail = ("\nGRANT SELECT ON ignition_real.* TO 'historian_ro'@'%';\n"
            "GRANT SELECT ON ignition_real.* TO 'historian_ro'@'localhost';\n")
    return head + dump + tail


def main():
    pg_container, my_container = sys.argv[1:3]
    for name, text in (('real-pg.sql', pg(pg_container)), ('real-mysql.sql', mysql(my_container))):
        with open(os.path.join(HERE, name), 'w') as f:
            f.write(text if text.endswith('\n') else text + '\n')
        print(name, len(text), 'bytes')


if __name__ == '__main__':
    main()
