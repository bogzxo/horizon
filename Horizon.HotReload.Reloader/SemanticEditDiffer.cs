using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Microsoft.CodeAnalysis.Emit;

namespace Horizon.HotReload.Reloader;

internal sealed class SemanticEditDiffResult
{
    public bool IsRudeEdit { get; init; }
    public string? RudeReason { get; init; }
    public string? RudeFile { get; init; }
    public int RudeLine { get; init; } = 1;
    public IReadOnlyList<SemanticEdit> Edits { get; init; } = [];
    public IReadOnlySet<ISymbol> AddedSymbols { get; init; } = new HashSet<ISymbol>(SymbolEqualityComparer.Default);
    public IReadOnlyList<string> UpdatedTypes { get; init; } = [];

    public static SemanticEditDiffResult Rude(string reason, SyntaxNode node)
    {
        FileLinePositionSpan span = node.GetLocation().GetLineSpan();
        return new SemanticEditDiffResult
        {
            IsRudeEdit = true,
            RudeReason = reason,
            RudeFile = span.Path.Length > 0 ? span.Path : null,
            RudeLine = span.StartLinePosition.Line + 1,
        };
    }
}

internal static class SemanticEditDiffer
{
    public static SemanticEditDiffResult ComputeEdits(
        CSharpCompilation oldCompilation,
        CSharpCompilation newCompilation,
        SyntaxTree oldTree,
        SyntaxTree newTree)
    {
        SemanticModel oldModel = oldCompilation.GetSemanticModel(oldTree);
        SemanticModel newModel = newCompilation.GetSemanticModel(newTree);

        SyntaxNode oldRoot = oldTree.GetRoot();
        SyntaxNode newRoot = newTree.GetRoot();

        var edits = new List<SemanticEdit>();
        var addedSymbols = new HashSet<ISymbol>(SymbolEqualityComparer.Default);
        var updatedTypes = new HashSet<string>(StringComparer.Ordinal);

        // 1. Check top-level statements (<Program>$ / <Main>$)
        if (CheckTopLevelStatements(oldCompilation, newCompilation, oldRoot, newRoot, edits, updatedTypes, out SemanticEditDiffResult? topLevelRude))
            return topLevelRude!;

        // 2. Collect type declarations in oldTree and newTree keyed by metadata key
        Dictionary<string, (INamedTypeSymbol Symbol, BaseTypeDeclarationSyntax Syntax)> oldTypes = CollectTypes(oldModel, oldRoot);
        Dictionary<string, (INamedTypeSymbol Symbol, BaseTypeDeclarationSyntax Syntax)> newTypes = CollectTypes(newModel, newRoot);

        // Deleted or renamed types -> rude edit
        foreach (KeyValuePair<string, (INamedTypeSymbol Symbol, BaseTypeDeclarationSyntax Syntax)> kvp in oldTypes)
        {
            if (!newTypes.ContainsKey(kvp.Key))
            {
                return SemanticEditDiffResult.Rude(
                    $"Removing or renaming type '{kvp.Value.Symbol.ToDisplayString()}' requires rebuild and restart.",
                    kvp.Value.Syntax);
            }
        }

        // Added types -> rude edit if non-trivial, or Insert
        foreach (KeyValuePair<string, (INamedTypeSymbol Symbol, BaseTypeDeclarationSyntax Syntax)> kvp in newTypes)
        {
            if (!oldTypes.ContainsKey(kvp.Key))
            {
                edits.Add(new SemanticEdit(SemanticEditKind.Insert, null, kvp.Value.Symbol));
                addedSymbols.Add(kvp.Value.Symbol);
                CollectNestedAddedSymbols(kvp.Value.Symbol, addedSymbols);
                updatedTypes.Add(GetMetadataFullName(kvp.Value.Symbol));
                continue;
            }

            (INamedTypeSymbol oldType, BaseTypeDeclarationSyntax oldTypeSyntax) = oldTypes[kvp.Key];
            (INamedTypeSymbol newType, BaseTypeDeclarationSyntax newTypeSyntax) = kvp.Value;

            if (CheckTypeHeaderRudeEdits(oldType, newType, newTypeSyntax, out SemanticEditDiffResult? typeRude))
                return typeRude!;

            if (DiffTypeMembers(oldModel, newModel, oldType, newType, oldTypeSyntax, newTypeSyntax, edits, addedSymbols, updatedTypes, out SemanticEditDiffResult? memberRude))
                return memberRude!;
        }

        return new SemanticEditDiffResult
        {
            IsRudeEdit = false,
            Edits = edits,
            AddedSymbols = addedSymbols,
            UpdatedTypes = updatedTypes.ToArray(),
        };
    }

    private static bool CheckTopLevelStatements(
        CSharpCompilation oldCompilation,
        CSharpCompilation newCompilation,
        SyntaxNode oldRoot,
        SyntaxNode newRoot,
        List<SemanticEdit> edits,
        HashSet<string> updatedTypes,
        out SemanticEditDiffResult? rude)
    {
        rude = null;
        if (oldRoot is not CompilationUnitSyntax oldCu || newRoot is not CompilationUnitSyntax newCu)
            return false;

        List<GlobalStatementSyntax> oldGlobals = oldCu.Members.OfType<GlobalStatementSyntax>().ToList();
        List<GlobalStatementSyntax> newGlobals = newCu.Members.OfType<GlobalStatementSyntax>().ToList();

        if (oldGlobals.Count == 0 && newGlobals.Count == 0)
            return false;

        if ((oldGlobals.Count == 0) != (newGlobals.Count == 0))
        {
            SyntaxNode anchor = newGlobals.Count > 0 ? newGlobals[0] : (SyntaxNode)newCu;
            rude = SemanticEditDiffResult.Rude("Adding or removing top-level statements requires rebuild and restart.", anchor);
            return true;
        }

        bool changed = oldGlobals.Count != newGlobals.Count;
        if (!changed)
        {
            for (int i = 0; i < oldGlobals.Count; i++)
            {
                if (!oldGlobals[i].IsEquivalentTo(newGlobals[i], topLevel: false))
                {
                    changed = true;
                    break;
                }
            }
        }

        if (!changed)
            return false;

        IMethodSymbol? oldEntry = oldCompilation.GetEntryPoint(CancellationToken.None);
        IMethodSymbol? newEntry = newCompilation.GetEntryPoint(CancellationToken.None);
        if (oldEntry is null || newEntry is null)
        {
            rude = SemanticEditDiffResult.Rude("Top-level entry point changed structurally; rebuild required.", newGlobals[0]);
            return true;
        }

        edits.Add(new SemanticEdit(SemanticEditKind.Update, oldEntry, newEntry));
        if (newEntry.ContainingType is not null)
            updatedTypes.Add(GetMetadataFullName(newEntry.ContainingType));

        return false;
    }

    private static Dictionary<string, (INamedTypeSymbol Symbol, BaseTypeDeclarationSyntax Syntax)> CollectTypes(
        SemanticModel model,
        SyntaxNode root)
    {
        var result = new Dictionary<string, (INamedTypeSymbol, BaseTypeDeclarationSyntax)>(StringComparer.Ordinal);
        foreach (BaseTypeDeclarationSyntax decl in root.DescendantNodes().OfType<BaseTypeDeclarationSyntax>())
        {
            if (model.GetDeclaredSymbol(decl) is not INamedTypeSymbol symbol)
                continue;

            string key = GetMetadataFullName(symbol);
            result.TryAdd(key, (symbol, decl));
        }

        return result;
    }

    private static bool CheckTypeHeaderRudeEdits(
        INamedTypeSymbol oldType,
        INamedTypeSymbol newType,
        BaseTypeDeclarationSyntax newSyntax,
        out SemanticEditDiffResult? rude)
    {
        rude = null;

        if (oldType.TypeKind != newType.TypeKind || oldType.IsRecord != newType.IsRecord)
        {
            rude = SemanticEditDiffResult.Rude($"Changing kind of type '{newType.Name}' requires rebuild and restart.", newSyntax);
            return true;
        }

        if (oldType.DeclaredAccessibility != newType.DeclaredAccessibility
            || oldType.IsStatic != newType.IsStatic
            || oldType.IsAbstract != newType.IsAbstract
            || oldType.IsSealed != newType.IsSealed)
        {
            rude = SemanticEditDiffResult.Rude($"Changing modifiers of type '{newType.Name}' requires rebuild and restart.", newSyntax);
            return true;
        }

        if (oldType.Arity != newType.Arity)
        {
            rude = SemanticEditDiffResult.Rude($"Changing generic parameters of '{newType.Name}' requires rebuild and restart.", newSyntax);
            return true;
        }

        string oldBase = oldType.BaseType is not null ? GetMetadataFullName(oldType.BaseType) : "";
        string newBase = newType.BaseType is not null ? GetMetadataFullName(newType.BaseType) : "";
        if (!string.Equals(oldBase, newBase, StringComparison.Ordinal))
        {
            rude = SemanticEditDiffResult.Rude($"Changing base type of '{newType.Name}' requires rebuild and restart.", newSyntax);
            return true;
        }

        HashSet<string> oldIfaces = oldType.Interfaces.Select(GetMetadataFullName).ToHashSet(StringComparer.Ordinal);
        HashSet<string> newIfaces = newType.Interfaces.Select(GetMetadataFullName).ToHashSet(StringComparer.Ordinal);
        if (!oldIfaces.SetEquals(newIfaces))
        {
            rude = SemanticEditDiffResult.Rude($"Changing implemented interfaces of '{newType.Name}' requires rebuild and restart.", newSyntax);
            return true;
        }

        return false;
    }

    private static bool DiffTypeMembers(
        SemanticModel oldModel,
        SemanticModel newModel,
        INamedTypeSymbol oldType,
        INamedTypeSymbol newType,
        BaseTypeDeclarationSyntax oldTypeSyntax,
        BaseTypeDeclarationSyntax newTypeSyntax,
        List<SemanticEdit> edits,
        HashSet<ISymbol> addedSymbols,
        HashSet<string> updatedTypes,
        out SemanticEditDiffResult? rude)
    {
        rude = null;

        if (oldType.TypeKind == TypeKind.Enum || oldType.TypeKind == TypeKind.Interface)
        {
            if (!oldTypeSyntax.IsEquivalentTo(newTypeSyntax, topLevel: false))
            {
                rude = SemanticEditDiffResult.Rude($"Modifying enum or interface '{newType.Name}' requires rebuild and restart.", newTypeSyntax);
                return true;
            }
            return false;
        }

        // Fast path: entire type syntax unchanged modulo trivia
        if (oldTypeSyntax.IsEquivalentTo(newTypeSyntax, topLevel: false))
            return false;

        Dictionary<string, (ISymbol Symbol, SyntaxNode Syntax)> oldMembers = CollectDirectMembers(oldModel, oldTypeSyntax);
        Dictionary<string, (ISymbol Symbol, SyntaxNode Syntax)> newMembers = CollectDirectMembers(newModel, newTypeSyntax);

        bool typeUpdated = false;
        bool instanceInitializersChanged = false;
        bool staticInitializersChanged = false;

        // Deleted / renamed members -> rude edit
        foreach (KeyValuePair<string, (ISymbol Symbol, SyntaxNode Syntax)> kvp in oldMembers)
        {
            if (!newMembers.ContainsKey(kvp.Key))
            {
                rude = SemanticEditDiffResult.Rude(
                    $"Removing or changing signature of '{kvp.Value.Symbol.Name}' on '{oldType.Name}' requires rebuild and restart.",
                    newTypeSyntax);
                return true;
            }
        }

        // Added or modified members
        foreach (KeyValuePair<string, (ISymbol Symbol, SyntaxNode Syntax)> kvp in newMembers)
        {
            ISymbol newSym = kvp.Value.Symbol;
            SyntaxNode newDecl = kvp.Value.Syntax;

            if (!oldMembers.TryGetValue(kvp.Key, out (ISymbol Symbol, SyntaxNode Syntax) oldEntry))
            {
                if (newSym is IFieldSymbol newField)
                {
                    if (newType.TypeKind == TypeKind.Struct && !newField.IsStatic && !newField.IsConst)
                    {
                        rude = SemanticEditDiffResult.Rude(
                            $"Adding instance field '{newField.Name}' to struct '{newType.Name}' changes layout and requires restart.",
                            newDecl);
                        return true;
                    }

                    edits.Add(new SemanticEdit(SemanticEditKind.Insert, null, newField));
                    addedSymbols.Add(newField);
                    if (newField.IsStatic)
                        staticInitializersChanged = true;
                    else
                        instanceInitializersChanged = true;
                    typeUpdated = true;
                    continue;
                }

                if (newSym is IMethodSymbol or IPropertySymbol)
                {
                    edits.Add(new SemanticEdit(SemanticEditKind.Insert, null, newSym));
                    addedSymbols.Add(newSym);
                    if (newSym is IPropertySymbol addedProp)
                    {
                        if (addedProp.GetMethod is not null)
                            addedSymbols.Add(addedProp.GetMethod);
                        if (addedProp.SetMethod is not null)
                            addedSymbols.Add(addedProp.SetMethod);
                    }
                    typeUpdated = true;
                    continue;
                }

                rude = SemanticEditDiffResult.Rude($"Adding member '{newSym.Name}' on '{newType.Name}' requires rebuild and restart.", newDecl);
                return true;
            }

            ISymbol oldSym = oldEntry.Symbol;
            SyntaxNode oldDecl = oldEntry.Syntax;

            if (oldDecl.IsEquivalentTo(newDecl, topLevel: false))
                continue;

            if (CheckMemberSignatureRudeEdit(oldSym, newSym, newDecl, out rude))
                return true;

            if (newSym is IFieldSymbol && oldSym is IFieldSymbol oldField && newSym is IFieldSymbol newF)
            {
                if (newF.IsConst)
                {
                    rude = SemanticEditDiffResult.Rude(
                        $"Changing const field '{newF.Name}' requires rebuild and restart.",
                        newDecl);
                    return true;
                }

                if (newF.IsStatic)
                    staticInitializersChanged = true;
                else
                    instanceInitializersChanged = true;

                typeUpdated = true;
                continue;
            }

            if (newSym is IMethodSymbol newMethod && oldSym is IMethodSymbol oldMethod)
            {
                edits.Add(new SemanticEdit(SemanticEditKind.Update, oldMethod, newMethod));
                typeUpdated = true;
                continue;
            }

            if (newSym is IPropertySymbol newProp && oldSym is IPropertySymbol oldProp)
            {
                if ((oldProp.GetMethod is null) != (newProp.GetMethod is null)
                    || (oldProp.SetMethod is null) != (newProp.SetMethod is null))
                {
                    rude = SemanticEditDiffResult.Rude(
                        $"Adding or removing property accessors on '{newProp.Name}' requires rebuild and restart.",
                        newDecl);
                    return true;
                }

                if (oldProp.GetMethod is not null && newProp.GetMethod is not null)
                    edits.Add(new SemanticEdit(SemanticEditKind.Update, oldProp.GetMethod, newProp.GetMethod));
                if (oldProp.SetMethod is not null && newProp.SetMethod is not null)
                    edits.Add(new SemanticEdit(SemanticEditKind.Update, oldProp.SetMethod, newProp.SetMethod));

                if (newDecl is PropertyDeclarationSyntax propDecl && propDecl.Initializer is not null)
                {
                    if (newProp.IsStatic)
                        staticInitializersChanged = true;
                    else
                        instanceInitializersChanged = true;
                }

                typeUpdated = true;
            }
        }

        if (instanceInitializersChanged)
            AddConstructorUpdates(oldType, newType, isStatic: false, edits);
        if (staticInitializersChanged)
            AddConstructorUpdates(oldType, newType, isStatic: true, edits);

        if (typeUpdated)
            updatedTypes.Add(GetMetadataFullName(newType));

        return false;
    }

    private static void AddConstructorUpdates(
        INamedTypeSymbol oldType,
        INamedTypeSymbol newType,
        bool isStatic,
        List<SemanticEdit> edits)
    {
        IEnumerable<IMethodSymbol> oldCtors = oldType.Constructors.Where(c => c.IsStatic == isStatic);
        IEnumerable<IMethodSymbol> newCtors = newType.Constructors.Where(c => c.IsStatic == isStatic);

        foreach (IMethodSymbol newCtor in newCtors)
        {
            string key = GetMemberKey(newCtor);
            IMethodSymbol? oldCtor = oldCtors.FirstOrDefault(c => GetMemberKey(c) == key);
            if (oldCtor is null)
                continue;

            bool alreadyAdded = edits.Any(e => e.Kind == SemanticEditKind.Update && SymbolEqualityComparer.Default.Equals(e.NewSymbol, newCtor));
            if (!alreadyAdded)
                edits.Add(new SemanticEdit(SemanticEditKind.Update, oldCtor, newCtor));
        }
    }

    private static bool CheckMemberSignatureRudeEdit(
        ISymbol oldSym,
        ISymbol newSym,
        SyntaxNode newDecl,
        out SemanticEditDiffResult? rude)
    {
        rude = null;

        if (oldSym.IsStatic != newSym.IsStatic
            || oldSym.IsVirtual != newSym.IsVirtual
            || oldSym.IsAbstract != newSym.IsAbstract
            || oldSym.IsOverride != newSym.IsOverride
            || oldSym.DeclaredAccessibility != newSym.DeclaredAccessibility)
        {
            rude = SemanticEditDiffResult.Rude(
                $"Changing modifiers of '{newSym.Name}' requires rebuild and restart.",
                newDecl);
            return true;
        }

        if (oldSym is IMethodSymbol oldM && newSym is IMethodSymbol newM)
        {
            if (oldM.Arity != newM.Arity
                || !SymbolEqualityComparer.Default.Equals(oldM.ReturnType, newM.ReturnType))
            {
                rude = SemanticEditDiffResult.Rude(
                    $"Changing return type or generic arity of '{newM.Name}' requires rebuild and restart.",
                    newDecl);
                return true;
            }
        }
        else if (oldSym is IPropertySymbol oldP && newSym is IPropertySymbol newP)
        {
            if (!SymbolEqualityComparer.Default.Equals(oldP.Type, newP.Type))
            {
                rude = SemanticEditDiffResult.Rude(
                    $"Changing type of property '{newP.Name}' requires rebuild and restart.",
                    newDecl);
                return true;
            }
        }
        else if (oldSym is IFieldSymbol oldF && newSym is IFieldSymbol newF)
        {
            if (oldF.IsReadOnly != newF.IsReadOnly
                || oldF.IsConst != newF.IsConst
                || !SymbolEqualityComparer.Default.Equals(oldF.Type, newF.Type))
            {
                rude = SemanticEditDiffResult.Rude(
                    $"Changing type or modifiers of field '{newF.Name}' requires rebuild and restart.",
                    newDecl);
                return true;
            }
        }

        return false;
    }

    private static Dictionary<string, (ISymbol Symbol, SyntaxNode Syntax)> CollectDirectMembers(
        SemanticModel model,
        BaseTypeDeclarationSyntax typeSyntax)
    {
        var members = new Dictionary<string, (ISymbol, SyntaxNode)>(StringComparer.Ordinal);
        if (typeSyntax is not TypeDeclarationSyntax td)
            return members;

        foreach (MemberDeclarationSyntax member in td.Members)
        {
            if (member is BaseTypeDeclarationSyntax)
                continue; // Handled at type level

            if (member is FieldDeclarationSyntax fieldDecl)
            {
                foreach (VariableDeclaratorSyntax v in fieldDecl.Declaration.Variables)
                {
                    ISymbol? sym = model.GetDeclaredSymbol(v);
                    if (sym is not null)
                        members.TryAdd(GetMemberKey(sym), (sym, fieldDecl));
                }
                continue;
            }

            ISymbol? memberSym = model.GetDeclaredSymbol(member);
            if (memberSym is not null)
                members.TryAdd(GetMemberKey(memberSym), (memberSym, member));
        }

        return members;
    }

    private static void CollectNestedAddedSymbols(INamedTypeSymbol type, HashSet<ISymbol> added)
    {
        foreach (ISymbol member in type.GetMembers())
        {
            added.Add(member);
            if (member is INamedTypeSymbol nested)
                CollectNestedAddedSymbols(nested, added);
        }
    }

    private static string GetMemberKey(ISymbol symbol)
    {
        if (symbol is IMethodSymbol m)
        {
            string paramsSig = string.Join(",", m.Parameters.Select(p => $"{p.RefKind}:{GetTypeNameForKey(p.Type)}"));
            return $"M:{m.Name}`{m.Arity}({paramsSig})";
        }
        if (symbol is IPropertySymbol p)
        {
            string paramsSig = string.Join(",", p.Parameters.Select(pr => $"{pr.RefKind}:{GetTypeNameForKey(pr.Type)}"));
            return $"P:{p.Name}[{paramsSig}]";
        }
        if (symbol is IFieldSymbol f)
            return $"F:{f.Name}";
        if (symbol is IEventSymbol e)
            return $"E:{e.Name}";
        return $"{symbol.Kind}:{symbol.Name}";
    }

    private static string GetTypeNameForKey(ITypeSymbol type)
        => type.ToDisplayString(SymbolDisplayFormat.FullyQualifiedFormat);

    private static string GetMetadataFullName(INamedTypeSymbol symbol)
    {
        if (symbol.ContainingType is not null)
            return $"{GetMetadataFullName(symbol.ContainingType)}+{symbol.MetadataName}";

        string ns = symbol.ContainingNamespace is { IsGlobalNamespace: false }
            ? symbol.ContainingNamespace.ToDisplayString()
            : string.Empty;

        return ns.Length > 0 ? $"{ns}.{symbol.MetadataName}" : symbol.MetadataName;
    }
}
