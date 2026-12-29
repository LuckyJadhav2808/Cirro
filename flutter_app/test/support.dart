import 'package:stowage/core/core.dart';

Map<String, dynamic> item(
  String id,
  String name, {
  bool dir = false,
  int size = 0,
  bool favorite = false,
}) => {
  'id': id,
  'name': name,
  'dir': dir,
  'size': size,
  'modified': 1790000000,
  'path': '',
  'icon': '',
  'tags': <String>[],
  'versions': <Object>[],
  'favorite': favorite,
  'offline': false,
  'damaged': false,
};

/// Answers commands from memory and records what the UI asked for.
class FakeCore implements Core {
  final calls = <(String, Map<String, Object?>)>[];
  bool locked = false;
  List<Map<String, dynamic>> items = [
    item('1', 'Holiday photos', dir: true),
    item('2', 'Work', dir: true),
    item('3', 'Budget 2026.xlsx', size: 48213),
    item('4', 'Lisbon.mp4', size: 734003200, favorite: true),
    item('5', 'Passport scan.pdf', size: 1240000),
  ];

  @override
  Future<dynamic> call(
    String cmd, [
    Map<String, Object?> args = const {},
  ]) async {
    calls.add((cmd, args));
    return switch (cmd) {
      'accounts.list' => [
        {'id': 'a', 'name': 'Sam', 'signed_in': true},
      ],
      'drives.list' => {
        'offline': false,
        'drives': [
          {
            'channel': 1,
            'name': locked ? null : 'My drive',
            'encrypted': locked,
            'locked': locked,
          },
        ],
      },
      'ls' => {'items': items, 'total': items.length, 'crumbs': <Object>[]},
      'queue.list' => {'tasks': <Object>[], 'held': false},
      _ => <String, dynamic>{},
    };
  }
}
