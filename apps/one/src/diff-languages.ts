// Language data ported from crates/waku-ui/src/md/highlight.rs.
export const defaults = {
  lineComments: ['//'],
  blockComment: ['/*', '*/'],
  strings: ['"', "'"],
  keywords: '',
  literals: 'true false null',
  types: '',
  extraIdentifier: '_',
  metaSigils: '',
  capitalizedTypes: true,
  callFunctions: true,
}
export const languages = [
  {
    tags: 'rust rs',
    keywords:
      'as async await break const continue crate dyn else enum extern fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait type unsafe use where while yield macro_rules',
    literals: 'true false None Some Ok Err',
    types: 'bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize',
    metaSigils: "'",
  },
  {
    tags: 'js jsx mjs cjs javascript node ts tsx mts cts typescript tsrx',
    strings: ['"', "'", '`'],
    keywords:
      'as async await break case catch class const continue debugger declare default delete do else enum export extends finally for from function get if implements import in infer instanceof interface keyof let namespace new of private protected public readonly return satisfies set static super switch this throw try type typeof var void while yield',
    literals: 'true false null undefined NaN Infinity',
    extraIdentifier: '_$',
    metaSigils: '@',
  },
  {
    tags: 'py python python3',
    lineComments: ['#'],
    blockComment: null,
    strings: ['"""', "'''", '"', "'"],
    keywords:
      'and as assert async await break class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return try while with yield',
    literals: 'True False None self cls',
    metaSigils: '@',
  },
  {
    tags: 'go golang',
    strings: ['"', '`', "'"],
    keywords:
      'break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var',
    literals:
      'true false nil iota bool byte error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64',
  },
  {
    tags: 'c h cc cpp c++ cxx hpp objc m',
    keywords:
      'auto break case class const constexpr continue default delete do else enum explicit extern for friend goto if inline namespace new operator override private protected public register return sizeof static struct switch template this throw try typedef typename union using virtual volatile while',
    literals:
      'true false NULL nullptr bool char double float int long short signed unsigned void size_t uint8_t uint32_t uint64_t',
    metaSigils: '#',
  },
  {
    tags: 'java kt kotlin scala cs csharp c#',
    keywords:
      'abstract as assert break case catch class companion const continue data def default do else enum extends final finally for fun if implements import instanceof interface internal is lateinit native new object open operator override package private protected public return sealed static super suspend switch synchronized this throw throws trait transient try val var volatile when while yield',
    literals: 'true false null boolean byte char double float int long short void String Unit',
    metaSigils: '@',
  },
  {
    tags: 'rb ruby gemfile rake',
    lineComments: ['#'],
    blockComment: null,
    keywords:
      'alias and begin break case class def defined? do else elsif end ensure for if in module next not or redo rescue retry return then undef unless until when while yield require require_relative attr_accessor attr_reader attr_writer',
    literals: 'true false nil self __FILE__ __dir__',
    extraIdentifier: '_?!',
    metaSigils: '@$:',
  },
  {
    tags: 'ex exs elixir heex eex leex',
    lineComments: ['#'],
    blockComment: null,
    strings: ['"""', "'''", '"', "'"],
    keywords:
      'after alias and case catch cond def defexception defguard defguardp defimpl defmacro defmacrop defmodule defoverridable defp defprotocol defstruct do else end fn for if import in not or quote raise receive require rescue retry super throw try unless unquote use when with',
    literals: 'true false nil __CALLER__ __DIR__ __ENV__ __MODULE__ __STACKTRACE__',
    extraIdentifier: '_?!',
    metaSigils: '@:',
  },
  {
    tags: 'lua',
    lineComments: ['--'],
    blockComment: ['--[[', ']]'],
    keywords:
      'and break do else elseif end for function goto if in local not or repeat return then until while',
    literals: 'true false nil self',
  },
  {
    tags: 'php php3 php4 php5 phtml',
    lineComments: ['//', '#'],
    keywords:
      'abstract and as break case catch class clone const continue declare default do echo else elseif enddeclare endfor endforeach endif endswitch endwhile enum extends final finally fn for foreach function global goto if implements include include_once instanceof insteadof interface isset list match namespace new or php print private protected public readonly require require_once return static switch throw trait try unset use var while xor yield',
    literals: 'true false null TRUE FALSE NULL this self parent',
    types: 'int float string bool array object void mixed iterable callable never',
    extraIdentifier: '_$',
  },
  {
    tags: 'swift',
    strings: ['"""', '"'],
    keywords:
      'actor as associatedtype async await break case catch class continue default defer deinit do else enum extension fallthrough fileprivate final for func guard if import in indirect init inout internal is lazy let mutating nonisolated open operator private protocol public repeat rethrows return self static struct subscript super switch throw throws try typealias var where while',
    literals: 'true false nil Any Bool Double Int String Void some',
    metaSigils: '@#',
  },
  {
    tags: 'dart',
    strings: ['"""', "'''", '"', "'"],
    keywords:
      'abstract as assert async await base break case catch class const continue covariant default deferred do else enum export extends extension external factory final finally for get hide if implements import in interface is late library mixin new of on operator part required rethrow return sealed set show static super switch sync this throw try typedef var when while with yield',
    types:
      'bool double dynamic int num void Function Future Iterable List Map Never Null Object Record Set Stream String Symbol',
    metaSigils: '@',
  },
  {
    tags: 'zig zon',
    blockComment: null,
    keywords:
      'addrspace align allowzero and anyframe anytype asm async await break callconv catch comptime const continue defer do else enum errdefer error export extern fn for if inline linksection noalias noinline nosuspend opaque or orelse packed pub resume return struct suspend switch test threadlocal try union unreachable usingnamespace var volatile while',
    literals: 'true false null undefined',
    types:
      'anyerror anyopaque bool c_char c_int c_long c_longdouble c_longlong c_short c_uint c_ulong c_ulonglong c_ushort c_void comptime_float comptime_int f16 f32 f64 f80 f128 i8 i16 i32 i64 i128 isize noreturn type u8 u16 u32 u64 u128 usize void',
    metaSigils: '@',
  },
  { tags: 'json jsonc json5', strings: ['"'], capitalizedTypes: false, callFunctions: false },
  {
    tags: 'yaml yml',
    lineComments: ['#'],
    blockComment: null,
    literals: 'true false null yes no on off ~',
    capitalizedTypes: false,
    callFunctions: false,
  },
  {
    tags: 'toml ini cfg',
    lineComments: ['#'],
    blockComment: null,
    strings: ['"""', '"', "'"],
    literals: 'true false',
    capitalizedTypes: false,
    callFunctions: false,
  },
  {
    tags: 'sh bash zsh shell shellscript console fish dockerfile docker makefile make',
    lineComments: ['#'],
    blockComment: null,
    keywords:
      'case do done elif else esac export fi for function if in local return select then until while ARG COPY CMD ENV EXPOSE FROM RUN WORKDIR ENTRYPOINT',
    literals: 'true false',
    extraIdentifier: '_-',
    metaSigils: '$',
    capitalizedTypes: false,
  },
  {
    tags: 'css scss sass less',
    lineComments: [],
    keywords: 'important media keyframes import supports font-face from to and not only',
    literals: 'auto none inherit initial unset transparent',
    extraIdentifier: '_-',
    metaSigils: '@$#.&',
    capitalizedTypes: false,
  },
  {
    tags: 'html htm xml svg vue svelte astro',
    lineComments: [],
    blockComment: ['<!--', '-->'],
    literals: '',
    extraIdentifier: '_-:',
    capitalizedTypes: false,
    callFunctions: false,
  },
  {
    tags: 'sql postgres postgresql mysql sqlite',
    lineComments: ['--', '#'],
    strings: ["'", '"'],
    keywords:
      'add all alter and as asc begin between by case cast column commit constraint create cross default delete desc distinct drop else end exists foreign from full group having if in index inner insert into is join key left like limit not offset on or order outer primary references returning right rollback select set table then transaction union unique update values view when where with',
    literals: 'null true false',
    capitalizedTypes: false,
  },
]
