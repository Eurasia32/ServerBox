import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart'
    show TargetPlatform, debugDefaultTargetPlatformOverride;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:server_box/data/model/server/remote_desktop.dart';
import 'package:server_box/view/page/remote_desktop/frame_decoder.dart';
import 'package:server_box/view/page/remote_desktop/geometry.dart';
import 'package:server_box/view/page/remote_desktop/input.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('fit transform maps and clips viewport coordinates', () {
    final transform = RemoteDesktopViewportTransform.calculate(
      viewport: const Size(1000, 700),
      desktop: const Size(800, 600),
      mode: RemoteDesktopScaleMode.fit,
    );
    expect(transform.destination.left, closeTo(33.333, 0.001));
    expect(transform.destination.width, closeTo(933.333, 0.001));
    expect(transform.destination.height, 700);
    final center = transform.toRemote(transform.destination.center)!;
    expect(center.dx, closeTo(400, 0.0001));
    expect(center.dy, closeTo(300, 0.0001));
    expect(transform.toRemote(Offset.zero), isNull);
    expect(transform.toRemote(Offset.zero, clamp: true), const Offset(0, 0));
  });

  test('RDP and VNC keys use protocol-specific codes', () {
    final event = KeyDownEvent(
      physicalKey: PhysicalKeyboardKey.delete,
      logicalKey: LogicalKeyboardKey.delete,
      timeStamp: Duration.zero,
    );
    final rdp = remoteDesktopKeyFor(event, RemoteDesktopProtocol.rdp)!;
    final vnc = remoteDesktopKeyFor(event, RemoteDesktopProtocol.vnc)!;
    expect((rdp.code, rdp.extended), (0x53, true));
    expect((vnc.code, vnc.extended), (0xffff, false));
  });

  test('losing focus releases all remotely held keys', () {
    var releases = 0;
    final sent = <(int, bool)>[];
    final controller = RemoteDesktopInputController(
      protocol: RemoteDesktopProtocol.rdp,
      sendKey: (code, down, _) => sent.add((code, down)),
      sendText: (_) {},
      releaseRemoteKeys: () => releases++,
    );
    controller.handle(
      KeyDownEvent(
        physicalKey: PhysicalKeyboardKey.controlLeft,
        logicalKey: LogicalKeyboardKey.controlLeft,
        timeStamp: Duration.zero,
      ),
    );
    controller.releaseAll();
    expect(sent, [(0x1d, true)]);
    expect(releases, 1);
  });

  group('a keyboard on VNC', () {
    late List<(int, bool)> sent;
    late RemoteDesktopInputController controller;

    setUp(() {
      sent = [];
      controller = RemoteDesktopInputController(
        protocol: RemoteDesktopProtocol.vnc,
        sendKey: (code, down, _) => sent.add((code, down)),
        sendText: (text) => fail('as text: $text'),
        releaseRemoteKeys: () {},
      );
      HardwareKeyboard.instance.addHandler(controller.handle);
    });
    tearDown(() => HardwareKeyboard.instance.removeHandler(controller.handle));

    testWidgets('types capitals, and lets go of what it pressed', (tester) async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.keyA, character: 'A');
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.keyA, character: 'a');
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyA);
      expect(sent, [
        (0xffe1, true),
        (0x41, true),
        (0xffe1, false),
        (0x41, true),
        (0x41, false),
      ]);
    });

    testWidgets('types what the layout gives for a key', (tester) async {
      await tester.sendKeyEvent(LogicalKeyboardKey.digit1, character: '!');
      await tester.sendKeyEvent(LogicalKeyboardKey.keyF, character: 'а');
      expect(sent, [
        (0x21, true),
        (0x21, false),
        (0x01000430, true),
        (0x01000430, false),
      ]);
    });

    testWidgets('names the key in a shortcut', (tester) async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC, character: '\x03');
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC, character: '\x03');
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      // As Linux reports it: the layout's letter, Russian here.
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC, character: 'с');
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.altLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyF, character: 'ƒ');
      await tester.sendKeyUpEvent(LogicalKeyboardKey.altLeft);
      expect([
        for (final (code, down) in sent)
          if (down) code,
      ], [0xffe3, 0x63, 0xffe1, 0x43, 0x63, 0xffe9, 0x66]);
    });

    testWidgets('ignores CapsLock for shortcuts', (tester) async {
      await tester.sendKeyEvent(LogicalKeyboardKey.capsLock);
      try {
        await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyC, character: '\x03');
        await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyC, character: '\x03');
        await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      } finally {
        // Turn CapsLock back off so HardwareKeyboard state stays clean.
        await tester.sendKeyEvent(LogicalKeyboardKey.capsLock);
      }
      expect([
        for (final (code, down) in sent)
          if (down) code,
      ], [0xffe5, 0xffe3, 0x63, 0xffe1, 0x43, 0xffe5]);
    });

    testWidgets('sends AltGr characters on non-Apple layouts only', (
      tester,
    ) async {
      // Linux Right Alt acts as AltGr; Left Ctrl + Right Alt stays a shortcut.
      debugDefaultTargetPlatformOverride = TargetPlatform.linux;
      try {
        await tester.sendKeyDownEvent(LogicalKeyboardKey.altRight);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyQ, character: '@');
        await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyC, character: 'с');
        await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.altRight);
      } finally {
        debugDefaultTargetPlatformOverride = null;
      }

      // Windows AltGr synthesizes Left Ctrl + Right Alt.
      debugDefaultTargetPlatformOverride = TargetPlatform.windows;
      try {
        await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
        await tester.sendKeyDownEvent(LogicalKeyboardKey.altRight);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyE, character: '€');
        await tester.sendKeyUpEvent(LogicalKeyboardKey.altRight);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      } finally {
        debugDefaultTargetPlatformOverride = null;
      }

      // macOS/iOS Right Option keeps the shortcut logical key.
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      try {
        await tester.sendKeyDownEvent(LogicalKeyboardKey.altRight);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyF, character: 'ƒ');
        await tester.sendKeyUpEvent(LogicalKeyboardKey.altRight);
      } finally {
        debugDefaultTargetPlatformOverride = null;
      }

      expect(
        [
          for (final (code, down) in sent)
            if (down) code,
        ],
        [
          0xffea,
          0x40,
          0xffe3,
          0x63,
          0xffe3,
          0xffea,
          0x010020ac,
          0xffea,
          0x66,
        ],
      );
    });
  });

  test('the Enter of the number pad is Enter', () {
    const event = KeyDownEvent(
      physicalKey: PhysicalKeyboardKey.numpadEnter,
      logicalKey: LogicalKeyboardKey.numpadEnter,
      character: '\r',
      timeStamp: Duration.zero,
    );
    expect(
      remoteDesktopKeyFor(event, RemoteDesktopProtocol.rdp),
      const RemoteDesktopKey(0x1c, extended: true),
    );
    expect(
      remoteDesktopKeyFor(event, RemoteDesktopProtocol.vnc),
      const RemoteDesktopKey(0xff8d),
    );
  });

  test('frame decoder keeps only the latest queued frame', () async {
    final first = Completer<ui.Image>();
    var calls = 0;
    Future<ui.Image> decode(
      Uint8List _,
      int width,
      int height,
      ui.PixelFormat format,
    ) {
      calls++;
      if (calls == 1) return first.future;
      return _emptyImage(width, height);
    }

    final decoder = RemoteDesktopFrameDecoder(decode: decode);
    decoder.submit(
      pixels: Uint8List(4),
      width: 1,
      height: 1,
      sequence: BigInt.one,
    );
    decoder.submit(
      pixels: Uint8List(4),
      width: 1,
      height: 1,
      sequence: BigInt.two,
    );
    decoder.submit(
      pixels: Uint8List(4),
      width: 1,
      height: 1,
      sequence: BigInt.from(3),
    );
    first.complete(await _emptyImage(1, 1));
    await pumpEventQueue(times: 10);
    expect(calls, 2);
    expect(decoder.sequence, BigInt.from(3));
    decoder.dispose();
  });
}

Future<ui.Image> _emptyImage(int width, int height) {
  final recorder = ui.PictureRecorder();
  final canvas = ui.Canvas(recorder);
  canvas.drawColor(const ui.Color(0xff000000), ui.BlendMode.src);
  return recorder.endRecording().toImage(width, height);
}
