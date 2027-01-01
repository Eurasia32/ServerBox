import 'package:flutter_test/flutter_test.dart';
import 'package:server_box/core/utils/secure_token.dart';

void main() {
  group('secureRandomBytes', () {
    test('returns requested length including zero', () {
      expect(secureRandomBytes(0), isEmpty);
      expect(secureRandomBytes(16), hasLength(16));
      expect(secureRandomBytes(32), hasLength(32));
    });

    test('produces distinct buffers across calls', () {
      final a = secureRandomBytes(32);
      final b = secureRandomBytes(32);
      expect(a, isNot(equals(b)));
    });
  });

  group('secureHexToken', () {
    test('handles zero length', () {
      expect(secureHexToken(0), isEmpty);
    });

    test('returns exact 2 * byteLength lowercase hex with leading zeros', () {
      final hexPattern = RegExp(r'^[0-9a-f]+$');
      // Sample enough 1-byte tokens to hit < 0x10 and verify 2-char padding.
      final oneByteTokens = List.generate(128, (_) => secureHexToken(1));
      for (final token in oneByteTokens) {
        expect(token, hasLength(2));
        expect(hexPattern.hasMatch(token), isTrue);
      }

      final t1 = secureHexToken(24);
      final t2 = secureHexToken(24);
      expect(t1, hasLength(48));
      expect(t2, hasLength(48));
      expect(hexPattern.hasMatch(t1), isTrue);
      expect(hexPattern.hasMatch(t2), isTrue);
      expect(t1, isNot(equals(t2)));
    });
  });

  group('constantTimeEquals', () {
    test('accepts equal ASCII, UTF-8, and empty strings', () {
      expect(constantTimeEquals('', ''), isTrue);
      expect(constantTimeEquals('sbt_0123456789abcdef', 'sbt_0123456789abcdef'), isTrue);
      expect(constantTimeEquals('密钥-🔑-αβγ', '密钥-🔑-αβγ'), isTrue);
    });

    test('rejects single-byte and length differences', () {
      expect(constantTimeEquals('secret-token-1', 'secret-token-2'), isFalse);
      expect(constantTimeEquals('Secret-token-1', 'secret-token-1'), isFalse);
      expect(constantTimeEquals('secret', 'secret!'), isFalse);
      expect(constantTimeEquals('secret!', 'secret'), isFalse);
      expect(constantTimeEquals('', 'a'), isFalse);
      expect(constantTimeEquals('a', ''), isFalse);
    });

    test('rejects equal UTF-16 length strings with different UTF-8 byte lengths', () {
      // Both have UTF-16 `.length == 2`, but 'aa' is 2 UTF-8 bytes and 'éa' is 3.
      const ascii = 'aa';
      const multiByte = 'éa';
      expect(ascii.length, equals(multiByte.length));
      expect(constantTimeEquals(ascii, multiByte), isFalse);
      expect(constantTimeEquals(multiByte, ascii), isFalse);
    });
  });
}
