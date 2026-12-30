"""JSON schemas of the `mcp.types` content models, for tools of a ported mcp 1.x
server whose return annotation names them: that SDK publishes the models'
schemas as the tool's `outputSchema` and their full dump as `structuredContent`.
"""

# As mcp 1.30.0 writes them: TypeAdapter(list[ContentBlock]).json_schema()["$defs"].
DEFS = {'Annotations': {'additionalProperties': True,
                 'properties': {'audience': {'anyOf': [{'items': {'enum': ['user', 'assistant'], 'type': 'string'},
                                                        'type': 'array'},
                                                       {'type': 'null'}],
                                             'default': None,
                                             'title': 'Audience'},
                                'priority': {'anyOf': [{'maximum': 1.0, 'minimum': 0.0, 'type': 'number'},
                                                       {'type': 'null'}],
                                             'default': None,
                                             'title': 'Priority'}},
                 'title': 'Annotations',
                 'type': 'object'},
 'AudioContent': {'additionalProperties': True,
                  'description': 'Audio content for a message.',
                  'properties': {'_meta': {'anyOf': [{'additionalProperties': True, 'type': 'object'},
                                                     {'type': 'null'}],
                                           'default': None,
                                           'title': 'Meta'},
                                 'annotations': {'anyOf': [{'$ref': '#/$defs/Annotations'}, {'type': 'null'}],
                                                 'default': None},
                                 'data': {'title': 'Data', 'type': 'string'},
                                 'mimeType': {'title': 'Mimetype', 'type': 'string'},
                                 'type': {'const': 'audio', 'title': 'Type', 'type': 'string'}},
                  'required': ['type', 'data', 'mimeType'],
                  'title': 'AudioContent',
                  'type': 'object'},
 'BlobResourceContents': {'additionalProperties': True,
                          'description': 'Binary contents of a resource.',
                          'properties': {'_meta': {'anyOf': [{'additionalProperties': True, 'type': 'object'},
                                                             {'type': 'null'}],
                                                   'default': None,
                                                   'title': 'Meta'},
                                         'blob': {'title': 'Blob', 'type': 'string'},
                                         'mimeType': {'anyOf': [{'type': 'string'}, {'type': 'null'}],
                                                      'default': None,
                                                      'title': 'Mimetype'},
                                         'uri': {'format': 'uri', 'minLength': 1, 'title': 'Uri', 'type': 'string'}},
                          'required': ['uri', 'blob'],
                          'title': 'BlobResourceContents',
                          'type': 'object'},
 'EmbeddedResource': {'additionalProperties': True,
                      'description': 'The contents of a resource, embedded into a prompt or tool call result.\n'
                                     '\n'
                                     'It is up to the client how best to render embedded resources for the benefit\n'
                                     'of the LLM and/or the user.',
                      'properties': {'_meta': {'anyOf': [{'additionalProperties': True, 'type': 'object'},
                                                         {'type': 'null'}],
                                               'default': None,
                                               'title': 'Meta'},
                                     'annotations': {'anyOf': [{'$ref': '#/$defs/Annotations'}, {'type': 'null'}],
                                                     'default': None},
                                     'resource': {'anyOf': [{'$ref': '#/$defs/TextResourceContents'},
                                                            {'$ref': '#/$defs/BlobResourceContents'}],
                                                  'title': 'Resource'},
                                     'type': {'const': 'resource', 'title': 'Type', 'type': 'string'}},
                      'required': ['type', 'resource'],
                      'title': 'EmbeddedResource',
                      'type': 'object'},
 'Icon': {'additionalProperties': True,
          'description': 'An icon for display in user interfaces.',
          'properties': {'mimeType': {'anyOf': [{'type': 'string'}, {'type': 'null'}],
                                      'default': None,
                                      'title': 'Mimetype'},
                         'sizes': {'anyOf': [{'items': {'type': 'string'}, 'type': 'array'}, {'type': 'null'}],
                                   'default': None,
                                   'title': 'Sizes'},
                         'src': {'title': 'Src', 'type': 'string'}},
          'required': ['src'],
          'title': 'Icon',
          'type': 'object'},
 'ImageContent': {'additionalProperties': True,
                  'description': 'Image content for a message.',
                  'properties': {'_meta': {'anyOf': [{'additionalProperties': True, 'type': 'object'},
                                                     {'type': 'null'}],
                                           'default': None,
                                           'title': 'Meta'},
                                 'annotations': {'anyOf': [{'$ref': '#/$defs/Annotations'}, {'type': 'null'}],
                                                 'default': None},
                                 'data': {'title': 'Data', 'type': 'string'},
                                 'mimeType': {'title': 'Mimetype', 'type': 'string'},
                                 'type': {'const': 'image', 'title': 'Type', 'type': 'string'}},
                  'required': ['type', 'data', 'mimeType'],
                  'title': 'ImageContent',
                  'type': 'object'},
 'ResourceLink': {'additionalProperties': True,
                  'description': 'A resource that the server is capable of reading, included in a prompt or tool '
                                 'call result.\n'
                                 '\n'
                                 'Note: resource links returned by tools are not guaranteed to appear in the results '
                                 'of `resources/list` requests.',
                  'properties': {'_meta': {'anyOf': [{'additionalProperties': True, 'type': 'object'},
                                                     {'type': 'null'}],
                                           'default': None,
                                           'title': 'Meta'},
                                 'annotations': {'anyOf': [{'$ref': '#/$defs/Annotations'}, {'type': 'null'}],
                                                 'default': None},
                                 'description': {'anyOf': [{'type': 'string'}, {'type': 'null'}],
                                                 'default': None,
                                                 'title': 'Description'},
                                 'icons': {'anyOf': [{'items': {'$ref': '#/$defs/Icon'}, 'type': 'array'},
                                                     {'type': 'null'}],
                                           'default': None,
                                           'title': 'Icons'},
                                 'mimeType': {'anyOf': [{'type': 'string'}, {'type': 'null'}],
                                              'default': None,
                                              'title': 'Mimetype'},
                                 'name': {'title': 'Name', 'type': 'string'},
                                 'size': {'anyOf': [{'type': 'integer'}, {'type': 'null'}],
                                          'default': None,
                                          'title': 'Size'},
                                 'title': {'anyOf': [{'type': 'string'}, {'type': 'null'}],
                                           'default': None,
                                           'title': 'Title'},
                                 'type': {'const': 'resource_link', 'title': 'Type', 'type': 'string'},
                                 'uri': {'format': 'uri', 'minLength': 1, 'title': 'Uri', 'type': 'string'}},
                  'required': ['name', 'uri', 'type'],
                  'title': 'ResourceLink',
                  'type': 'object'},
 'TextContent': {'additionalProperties': True,
                 'description': 'Text content for a message.',
                 'properties': {'_meta': {'anyOf': [{'additionalProperties': True, 'type': 'object'},
                                                    {'type': 'null'}],
                                          'default': None,
                                          'title': 'Meta'},
                                'annotations': {'anyOf': [{'$ref': '#/$defs/Annotations'}, {'type': 'null'}],
                                                'default': None},
                                'text': {'title': 'Text', 'type': 'string'},
                                'type': {'const': 'text', 'title': 'Type', 'type': 'string'}},
                 'required': ['type', 'text'],
                 'title': 'TextContent',
                 'type': 'object'},
 'TextResourceContents': {'additionalProperties': True,
                          'description': 'Text contents of a resource.',
                          'properties': {'_meta': {'anyOf': [{'additionalProperties': True, 'type': 'object'},
                                                             {'type': 'null'}],
                                                   'default': None,
                                                   'title': 'Meta'},
                                         'mimeType': {'anyOf': [{'type': 'string'}, {'type': 'null'}],
                                                      'default': None,
                                                      'title': 'Mimetype'},
                                         'text': {'title': 'Text', 'type': 'string'},
                                         'uri': {'format': 'uri', 'minLength': 1, 'title': 'Uri', 'type': 'string'}},
                          'required': ['uri', 'text'],
                          'title': 'TextResourceContents',
                          'type': 'object'}}


def closure(names):
    """The definitions `names` need, with the ones they refer to."""
    out, todo = {}, list(names)
    while todo:
        name = todo.pop()
        if name in out:
            continue
        out[name] = DEFS[name]
        todo.extend(_refs(DEFS[name]))
    return {name: out[name] for name in sorted(out)}


def _refs(node):
    if isinstance(node, dict):
        ref = node.get("$ref")
        if isinstance(ref, str):
            yield ref.rsplit("/", 1)[-1]
        for value in node.values():
            yield from _refs(value)
    elif isinstance(node, list):
        for value in node:
            yield from _refs(value)


def dump(name, compact):
    """`model_dump(mode="json", by_alias=True)` of the model `name`, from its
    content block without the absent fields."""
    out = {key: compact.get(key) for key in DEFS[name]["properties"]}
    resource = out.get("resource")
    if name == "EmbeddedResource" and isinstance(resource, dict):
        out["resource"] = dump("BlobResourceContents" if "blob" in resource else "TextResourceContents", resource)
    return out
