import 'dart:io';

import 'package:fl_lib/fl_lib.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:server_box/data/model/server/custom.dart';
import 'package:server_box/data/store/migrations/all.dart';
import 'package:server_box/data/store/migrations/m057_temp_unit.dart';
import 'package:server_box/data/store/schema.dart';
import 'package:server_box/data/store/server.dart';
import 'package:server_box/data/store/tables.dart';

void main() {
  setUp(() async {
    SqliteDb.openInMemory();
    await createTables(SqliteDb.instance);
    final db = SqliteDb.instance;
    db.execute('PRAGMA foreign_keys = OFF;');
    db.execute('DROP TABLE server;');
    // The table and the rows as v57 wrote them, never regenerated.
    db.execute(File('test/fixtures/schema/server_v57.sql').readAsStringSync());
    db.execute('UPDATE server SET updated_at = 42, rev = 3;');
    db.execute('PRAGMA foreign_keys = ON;');
  });

  tearDown(() async {
    await closeTables();
    await SqliteDb.close();
  });

  test('is the step from 57, which no older build reads', () {
    expect(kSchemaMigrations.whereType<TempUnitMigration>(), hasLength(1));
    expect(const TempUnitMigration().from, 57);
    expect(SchemaVersion.minReader(kSchemaMigrations, 58), 58);
  });

  test('every server reads as it did before', () async {
    await const TempUnitMigration().apply();

    ServerCustom? of(String id) => ServerStore().fetchOneRaw(id)!.custom;
    const logo = 'https://example.com/l.png';
    expect(of('plain'), isNull);
    // Read as none then, too: the switch had not been kept.
    expect(of('celsius'), isNull);
    expect(
      of('celsius-logo'),
      const ServerCustom(tempIsCelsius: true, logoUrl: logo),
    );
    expect(of('logo'), const ServerCustom(logoUrl: logo));
    expect(
      of('celsius-net'),
      const ServerCustom(tempIsCelsius: true, diskCountsNetwork: true),
    );

    // Not an edit: nothing to sync.
    expect(
      SqliteDb.instance.select(
        'SELECT 1 FROM server WHERE updated_at != 42 OR rev != 3;',
      ),
      isEmpty,
    );
  });
}
