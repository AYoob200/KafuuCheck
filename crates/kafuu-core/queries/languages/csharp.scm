(using_directive) @using_dir

(file_scoped_namespace_declaration
  name: (_) @namespace_name) @file_namespace

(namespace_declaration
  name: (_) @namespace_name) @block_namespace

(class_declaration
  name: (identifier) @type_name) @class_decl

(interface_declaration
  name: (identifier) @type_name) @interface_decl

(struct_declaration
  name: (identifier) @type_name) @struct_decl

(record_declaration
  name: (identifier) @type_name) @record_decl
