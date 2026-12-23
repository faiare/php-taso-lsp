<?php
// 基準: tolerant-php-parser（場所は環境変数 TOLERANT）。facts <dir> <out> <shard> <shards> | speed <listfile> | hold <listfile>
spl_autoload_register(function($c){ $f=getenv('TOLERANT').'/src/'.str_replace('\\','/',substr($c,strlen('Microsoft\\PhpParser\\'))).'.php'; if(is_file($f)) require $f; });
use Microsoft\PhpParser\{Parser,Token,MissingToken,Node}; use Microsoft\PhpParser\Node as N; use Microsoft\PhpParser\Node\Expression as X; use Microsoft\PhpParser\Node\Statement as St;
error_reporting(E_ALL & ~E_DEPRECATED); ini_set('memory_limit','-1');
$parser=new Parser; $mode=$argv[1];
if ($mode==='facts') { [, , $dir,$out,$s,$ns]=$argv; $fh=fopen("$out.$s",'w');
  $fs=glob("$dir/*.php"); sort($fs);
  foreach ($fs as $i=>$f) { if ($i%$ns!=$s) continue; $src=file_get_contents($f); $r=$parser->parseSourceFile($src); fwrite($fh,'@'.basename($f,'.php')."\n");
    $e=function($k,$t) use($fh,$src){ if ($t instanceof Token && !$t instanceof MissingToken) fwrite($fh,"$k {$t->start} ".$t->getText($src)."\n"); };
    foreach ($r->getDescendantNodes() as $n) {
      if ($n instanceof St\ClassDeclaration||$n instanceof St\InterfaceDeclaration||$n instanceof St\TraitDeclaration||$n instanceof St\EnumDeclaration) $e('C',$n->name);
      elseif ($n instanceof N\MethodDeclaration) $e('M',$n->name);
      elseif ($n instanceof St\FunctionDeclaration) $e('F',$n->name);
      elseif ($n instanceof X\MemberAccessExpression) { $e('A',$n->memberName); $o=$n->dereferencableExpression; if ($o && str_contains($t=$o->getText(),'zzRecv')) fwrite($fh,'R 0 '.preg_replace('/\s+/','',$t)."\n"); }
      elseif ($n instanceof X\ScopedPropertyAccessExpression) { $e('S',$n->memberName); $o=$n->scopeResolutionQualifier; if ($o instanceof Node && str_contains($o->getText(),'ZzRecv')) fwrite($fh,"R 0 ZzRecv\n"); }
    } }
} else { $srcs=array_map('file_get_contents',file($argv[2],FILE_IGNORE_NEW_LINES)); $bytes=array_sum(array_map('strlen',$srcs)); $t=hrtime(true); $keep=[];
  foreach ($srcs as $x) { $r=$parser->parseSourceFile($x); if ($mode==='hold') $keep[]=$r; }
  $ms=(hrtime(true)-$t)/1e6; printf("tolerant %s files=%d MB=%.1f ms=%.0f MB/s=%.1f mem=%.0fMB\n",$mode,count($srcs),$bytes/1e6,$ms,$bytes/1e3/$ms,memory_get_usage()/1e6); }
