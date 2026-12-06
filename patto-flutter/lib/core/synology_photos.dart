import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';

import '../src/rust/frb_api.dart' as rust;
import 'embed_lookup.dart';

/// User-configured Synology Photos credentials for private `#/personal_space/...`
/// and `#/shared_space/...` embed links.
///
/// [password] and [deviceId] are secrets and stored only in
/// `FlutterSecureStorage`.
@immutable
class SynologyPhotosAccount {
  const SynologyPhotosAccount({
    this.hosts = const [],
    this.account = '',
    this.password = '',
    this.deviceId = '',
    this.deviceName = defaultDeviceName,
  });

  static const defaultDeviceName = 'patto-flutter';

  final List<String> hosts;
  final String account;
  final String password;
  final String deviceId;
  final String deviceName;

  bool get isConfigured =>
      hosts.isNotEmpty && account.isNotEmpty && password.isNotEmpty;

  SynologyPhotosAccount copyWith({
    List<String>? hosts,
    String? account,
    String? password,
    String? deviceId,
    String? deviceName,
  }) {
    return SynologyPhotosAccount(
      hosts: hosts ?? this.hosts,
      account: account ?? this.account,
      password: password ?? this.password,
      deviceId: deviceId ?? this.deviceId,
      deviceName: deviceName ?? this.deviceName,
    );
  }

  bool matchesHost(String targetHost) {
    final target = normalizeHostKey(targetHost);
    if (target == null) return false;
    final targetBare = target.split(':').first;
    for (final raw in hosts) {
      final norm = normalizeHostKey(raw);
      if (norm == null) continue;
      if (norm == target) return true;
      if (!norm.contains(':') && norm == targetBare) return true;
    }
    return false;
  }

  static String? normalizeHostKey(String input) {
    final trimmed = input.trim();
    if (trimmed.isEmpty) return null;
    final withScheme = trimmed.contains('://') ? trimmed : 'https://$trimmed';
    final uri = Uri.tryParse(withScheme);
    if (uri == null || uri.host.isEmpty) return null;
    final host = uri.host.toLowerCase();
    final hasExplicitPort =
        uri.hasPort &&
        !((uri.scheme == 'http' && uri.port == 80) ||
            (uri.scheme == 'https' && uri.port == 443));
    return hasExplicitPort ? '$host:${uri.port}' : host;
  }
}

/// Resolved thumbnail for a Synology Photos embed.
///
/// Public shares carry [thumbnailUrl] (directly fetchable `cover.jpg`).
/// Private items carry [localFile] (downloaded with the authenticated session
/// and stored under a stable cache filename so `_sid` never enters image cache
/// keys).
@immutable
class SynologyMedia {
  const SynologyMedia({
    this.thumbnailUrl,
    this.localFile,
    required this.isVideo,
    this.title,
  });

  final String? thumbnailUrl;
  final File? localFile;
  final bool isVideo;
  final String? title;
}

class SynologyLoginResult {
  const SynologyLoginResult({
    required this.sid,
    this.synotoken,
    this.deviceId,
  });

  final String sid;
  final String? synotoken;
  final String? deviceId;
}

class SynologyAuthException implements Exception {
  const SynologyAuthException(this.message, {this.code});

  final String message;
  final int? code;

  bool get needsOtp => code == 403 || code == 406;

  @override
  String toString() => message;
}

enum _Space { personal, shared, unknown }

class _ParsedUrl {
  const _ParsedUrl({
    required this.isPublic,
    required this.apiBase,
    required this.host,
    this.space = _Space.unknown,
    this.itemId,
    this.albumId,
    this.folderId,
  });

  final bool isPublic;
  final String apiBase;
  final String host;
  final _Space space;
  final int? itemId;
  final int? albumId;
  final int? folderId;
}

/// Resolves Synology Photos public share links and authenticated private links.
class SynologyPhotos {
  SynologyPhotos._();

  static SynologyPhotosAccount _account = const SynologyPhotosAccount();
  static final _sessions = <String, SynologyLoginResult>{};
  static final _lookups = <String, Future<SynologyMedia?>>{};
  static HttpClient? _client;

  static HttpClient get _http => _client ??= HttpClient()
    ..connectionTimeout = EmbedLookup.connectTimeout
    ..userAgent = rust.browserUserAgent();

  static bool isSynologyPhotosUrl(String url) => _parseUrl(url) != null;

  static void configure(SynologyPhotosAccount account) {
    final changed =
        account.account != _account.account ||
        account.password != _account.password ||
        account.deviceId != _account.deviceId ||
        account.deviceName != _account.deviceName ||
        account.hosts.join(',') != _account.hosts.join(',');
    _account = account;
    if (changed) {
      _sessions.clear();
      _lookups.clear();
    }
  }

  /// Authenticate via `SYNO.API.Auth` v6. Pass [otpCode] on first 2FA setup to
  /// receive a persistent `deviceId`.
  static Future<SynologyLoginResult> login({
    required String apiBase,
    required String account,
    required String password,
    String? otpCode,
    String? deviceId,
    String deviceName = SynologyPhotosAccount.defaultDeviceName,
  }) async {
    final base = apiBase.replaceAll(RegExp(r'/+$'), '');
    final uri = Uri.parse('$base/webapi/entry.cgi');
    final params = <String, String>{
      'api': 'SYNO.API.Auth',
      'version': '6',
      'method': 'login',
      'account': account,
      'passwd': password,
      'session': 'Photos',
      'format': 'sid',
      'enable_syno_token': 'yes',
    };
    if (otpCode != null && otpCode.trim().isNotEmpty) {
      params['otp_code'] = otpCode.trim();
      params['enable_device_token'] = 'yes';
      params['device_name'] = deviceName;
    } else if (deviceId != null && deviceId.trim().isNotEmpty) {
      params['device_id'] = deviceId.trim();
      params['device_name'] = deviceName;
    }

    final json = await _postFormJson(uri, params);
    if (json == null) {
      throw const SynologyAuthException('Failed to connect to Synology NAS');
    }
    if (json['success'] != true) {
      final err = json['error'];
      final code = err is Map ? (err['code'] as num?)?.toInt() : null;
      throw SynologyAuthException(_describeError(code), code: code);
    }
    final data = json['data'];
    if (data is! Map) {
      throw const SynologyAuthException('Missing data in login response');
    }
    final sid = data['sid'] as String?;
    if (sid == null || sid.isEmpty) {
      throw const SynologyAuthException('Missing sid in login response');
    }
    return SynologyLoginResult(
      sid: sid,
      synotoken: data['synotoken'] as String?,
      deviceId: data['did'] as String?,
    );
  }

  static Future<SynologyMedia?> lookup(String url) {
    final pending = _lookups.putIfAbsent(url, () {
      final future = _lookupUncached(url).timeout(
        const Duration(seconds: 15),
        onTimeout: () => null,
      );
      future.then((value) {
        if (value == null) {
          Timer(EmbedLookup.retryAfter, () => _lookups.remove(url));
        }
      });
      return future;
    });
    return pending;
  }

  static Future<SynologyMedia?> _lookupUncached(String url) async {
    try {
      final parsed = _parseUrl(url);
      if (parsed == null) return null;
      if (parsed.isPublic) {
        return await _lookupPublic(url);
      }
      return await _lookupPrivate(parsed);
    } catch (_) {
      return null;
    }
  }

  static Future<SynologyMedia?> _lookupPublic(String url) async {
    final uri = Uri.tryParse(url);
    if (uri == null || !uri.hasScheme) return null;
    final request = await _http.getUrl(uri);
    final response = await request.close();
    if (response.statusCode != HttpStatus.ok) {
      unawaited(response.drain<void>().catchError((_) {}));
      return null;
    }
    var finalUri = uri;
    for (final redirect in response.redirects) {
      finalUri = finalUri.resolveUri(redirect.location);
    }
    const end = '</head>';
    final html = StringBuffer();
    var size = 0;
    await for (final chunk in response.transform(
      const Utf8Decoder(allowMalformed: true),
    )) {
      html.write(chunk);
      size += chunk.length;
      if (html.toString().contains(end) || size > EmbedLookup.maxBytes) break;
    }
    final media = await rust.parseSynologyPublicSharePage(
      html: html.toString(),
      finalUrl: finalUri.toString(),
    );
    if (media == null) return null;
    return SynologyMedia(
      thumbnailUrl: media.thumbnailUrl,
      isVideo: media.isVideo,
      title: media.title,
    );
  }

  static Future<SynologyMedia?> _lookupPrivate(_ParsedUrl parsed) async {
    if (!_account.isConfigured || !_account.matchesHost(parsed.host)) {
      return null;
    }
    final spaces = parsed.space == _Space.unknown
        ? const [_Space.personal, _Space.shared]
        : [parsed.space];

    for (var attempt = 0; attempt < 2; attempt++) {
      final session = await _getOrLogin(parsed.apiBase, forceRefresh: attempt > 0);
      if (session == null) return null;

      Map<String, Object?>? item;
      _Space? resolvedSpace;
      var expired = false;

      for (final space in spaces) {
        final res = await _fetchItem(parsed, space, session);
        if (res == null) continue;
        if (res['success'] != true) {
          final err = res['error'];
          final code = err is Map ? (err['code'] as num?)?.toInt() : null;
          if ((code == 119 || code == 105) && attempt == 0) {
            expired = true;
            break;
          }
          return null;
        }
        final data = res['data'];
        final list = data is Map ? data['list'] : null;
        if (list is List && list.isNotEmpty && list.first is Map) {
          item = (list.first as Map).cast<String, Object?>();
          resolvedSpace = space;
          break;
        }
      }

      if (expired) continue;
      if (item == null || resolvedSpace == null) return null;

      final itemId = (item['id'] as num?)?.toInt();
      final additional = item['additional'];
      final thumb = additional is Map ? additional['thumbnail'] : null;
      final cacheKey = thumb is Map ? thumb['cache_key'] as String? : null;
      if (itemId == null || cacheKey == null || cacheKey.isEmpty) return null;
      final unitId = (thumb is Map ? (thumb['unit_id'] as num?)?.toInt() : null) ?? itemId;
      final isVideo = item['type'] == 'video';
      final title = item['filename'] as String?;

      final file = await _downloadPrivateThumb(
        apiBase: parsed.apiBase,
        host: parsed.host,
        space: resolvedSpace,
        unitId: unitId,
        cacheKey: cacheKey,
        session: session,
      );
      if (file == null) {
        if (attempt == 0) continue;
        return null;
      }
      return SynologyMedia(localFile: file, isVideo: isVideo, title: title);
    }
    return null;
  }

  static Future<SynologyLoginResult?> _getOrLogin(
    String apiBase, {
    required bool forceRefresh,
  }) async {
    if (!forceRefresh && _sessions.containsKey(apiBase)) {
      return _sessions[apiBase];
    }
    try {
      final session = await login(
        apiBase: apiBase,
        account: _account.account,
        password: _account.password,
        deviceId: _account.deviceId.isEmpty ? null : _account.deviceId,
        deviceName: _account.deviceName,
      );
      _sessions[apiBase] = session;
      return session;
    } catch (_) {
      return null;
    }
  }

  static Future<Map<String, Object?>?> _fetchItem(
    _ParsedUrl parsed,
    _Space space,
    SynologyLoginResult session,
  ) {
    final api = space == _Space.shared
        ? 'SYNO.FotoTeam.Browse.Item'
        : 'SYNO.Foto.Browse.Item';
    final params = <String, String>{
      'api': api,
      'version': '1',
      'additional': '["thumbnail"]',
      '_sid': session.sid,
    };
    if (parsed.itemId != null) {
      params['method'] = 'get';
      params['id'] = '[${parsed.itemId}]';
    } else if (parsed.albumId != null) {
      params['method'] = 'list';
      params['album_id'] = '${parsed.albumId}';
      params['offset'] = '0';
      params['limit'] = '1';
    } else if (parsed.folderId != null) {
      params['method'] = 'list';
      params['folder_id'] = '${parsed.folderId}';
      params['offset'] = '0';
      params['limit'] = '1';
    }
    final uri = Uri.parse('${parsed.apiBase}/webapi/entry.cgi');
    return _postFormJson(uri, params, session: session);
  }

  static Future<File?> _downloadPrivateThumb({
    required String apiBase,
    required String host,
    required _Space space,
    required int unitId,
    required String cacheKey,
    required SynologyLoginResult session,
  }) async {
    final safeKey = '${host}_${space.name}_${unitId}_$cacheKey'
        .replaceAll(RegExp(r'[^A-Za-z0-9_.-]'), '_');
    final dir = Directory('${Directory.systemTemp.path}/patto_synology_cache');
    final file = File('${dir.path}/$safeKey.jpg');
    if (await file.exists() && await file.length() > 0) {
      return file;
    }

    final api = space == _Space.shared
        ? 'SYNO.FotoTeam.Thumbnail'
        : 'SYNO.Foto.Thumbnail';
    final uri = Uri.parse('$apiBase/webapi/entry.cgi').replace(
      queryParameters: {
        'api': api,
        'version': '2',
        'method': 'get',
        'mode': 'download',
        'id': '$unitId',
        'type': 'unit',
        'size': 'xl',
        'cache_key': cacheKey,
        '_sid': session.sid,
      },
    );

    final request = await _http.getUrl(uri);
    request.headers.set('Cookie', 'id=${session.sid}');
    if (session.synotoken != null && session.synotoken!.isNotEmpty) {
      request.headers.set('X-SYNO-TOKEN', session.synotoken!);
    }
    final response = await request.close();
    final mime = response.headers.contentType?.mimeType ?? '';
    if (response.statusCode != HttpStatus.ok || !mime.startsWith('image/')) {
      unawaited(response.drain<void>().catchError((_) {}));
      return null;
    }
    final bytes = await consolidateHttpClientResponseBytes(response);
    if (bytes.isEmpty) return null;
    await dir.create(recursive: true);
    await file.writeAsBytes(bytes, flush: true);
    return file;
  }

  static Future<Map<String, Object?>?> _postFormJson(
    Uri uri,
    Map<String, String> params, {
    SynologyLoginResult? session,
  }) async {
    final request = await _http.postUrl(uri);
    request.headers.contentType = ContentType(
      'application',
      'x-www-form-urlencoded',
      charset: 'utf-8',
    );
    if (session != null) {
      request.headers.set('Cookie', 'id=${session.sid}');
      if (session.synotoken != null && session.synotoken!.isNotEmpty) {
        request.headers.set('X-SYNO-TOKEN', session.synotoken!);
      }
    }
    final body = params.entries
        .map(
          (e) =>
              '${Uri.encodeQueryComponent(e.key)}=${Uri.encodeQueryComponent(e.value)}',
        )
        .join('&');
    request.write(body);
    final response = await request.close();
    if (response.statusCode != HttpStatus.ok) {
      unawaited(response.drain<void>().catchError((_) {}));
      return null;
    }
    final text = await response
        .transform(const Utf8Decoder(allowMalformed: true))
        .join();
    final decoded = jsonDecode(text);
    return decoded is Map<String, Object?> ? decoded : null;
  }

  static _ParsedUrl? _parseUrl(String url) {
    final uri = Uri.tryParse(url);
    if (uri == null || (uri.scheme != 'http' && uri.scheme != 'https')) {
      return null;
    }
    if (uri.host.isEmpty) return null;
    final hostLower = uri.host.toLowerCase();
    final hasExplicitPort =
        uri.hasPort &&
        !((uri.scheme == 'http' && uri.port == 80) ||
            (uri.scheme == 'https' && uri.port == 443));
    final hostKey = hasExplicitPort ? '$hostLower:${uri.port}' : hostLower;
    final origin = '${uri.scheme}://$hostKey';
    final path = uri.path.replaceAll(RegExp(r'/+$'), '');

    final publicMatch = RegExp(
      r'^(/photo)?/mo/sharing/([A-Za-z0-9_-]{4,64})$',
    ).firstMatch(path);
    if (publicMatch != null) {
      final prefix = publicMatch.group(1) ?? '';
      return _ParsedUrl(
        isPublic: true,
        apiBase: '$origin$prefix',
        host: hostKey,
      );
    }

    if (uri.fragment.isEmpty) return null;
    final fragPath = uri.fragment.split('?').first;
    final segments = fragPath.split('/').where((s) => s.isNotEmpty).toList();
    if (segments.length < 2) return null;
    final space = switch (segments.first) {
      'personal_space' => _Space.personal,
      'shared_space' => _Space.shared,
      'album' => _Space.unknown,
      _ => null,
    };
    if (space == null) return null;

    final apiBase = (path == '/photo' || path.startsWith('/photo/'))
        ? '$origin/photo'
        : origin;

    int? findId(String marker) {
      for (var i = 0; i + 1 < segments.length; i++) {
        if (segments[i] == marker) {
          final id = int.tryParse(segments[i + 1]);
          if (id != null) return id;
        }
      }
      return null;
    }

    final itemId = findId('item');
    if (itemId != null) {
      return _ParsedUrl(
        isPublic: false,
        apiBase: apiBase,
        host: hostKey,
        space: space,
        itemId: itemId,
      );
    }
    final albumId = findId('album');
    if (albumId != null) {
      return _ParsedUrl(
        isPublic: false,
        apiBase: apiBase,
        host: hostKey,
        space: space,
        albumId: albumId,
      );
    }
    final folderId = findId('folder');
    if (folderId != null) {
      return _ParsedUrl(
        isPublic: false,
        apiBase: apiBase,
        host: hostKey,
        space: space,
        folderId: folderId,
      );
    }
    return null;
  }

  static String _describeError(int? code) => switch (code) {
    400 => 'Invalid account or password',
    401 => 'Account disabled',
    402 => 'Permission denied',
    403 => '2FA OTP code required',
    404 => 'Invalid 2FA OTP code',
    406 => '2FA is enforced for this account',
    407 => 'Blocked IP address',
    _ => 'Synology login failed (code ${code ?? "unknown"})',
  };
}
