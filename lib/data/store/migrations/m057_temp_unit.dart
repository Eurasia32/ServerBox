import 'package:fl_lib/fl_lib.dart';
import 'package:server_box/data/store/schema.dart';

/// `server.temp_is_celsius` says what it is named after.
///
/// A server without any custom setting was stored with 1, and 1 with nothing
/// else set was read back as no custom setting at all: the switch turned on
/// alone was off again. Such a row is 0 from here on, which is what it was
/// read as.
///
/// Not [olderBuildsRead]: a build before this writes 1 for a server without
/// settings, whose readings the next one would show 1000 times too high.
class TempUnitMigration extends SchemaMigration {
  const TempUnitMigration();

  @override
  int get from => 57;

  @override
  Future<void> apply() async {
    SqliteDb.instance.execute(
      'UPDATE server SET temp_is_celsius = 0 '
      'WHERE temp_is_celsius = 1 AND disk_counts_network = 0 '
      'AND prefer_temp_dev IS NULL AND logo_url IS NULL '
      'AND net_dev IS NULL AND script_dir IS NULL '
      'AND (geo_lat IS NULL OR geo_lon IS NULL);',
    );
  }
}
